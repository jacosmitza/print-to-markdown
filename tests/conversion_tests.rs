// Author: Jaco Smit & Google Gemini
// Date: 2026-12-29
// Purpose: Unit and integration tests covering security guards, filename sanitisation,
//          repeating header/footer stripping, 2-day log pruning, EML/PDF/DOCX conversion,
//          encrypted PDF rejection, and output folder resolution.

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::NaiveDate;
use lopdf::{dictionary, Document, Object, Stream};
use print_to_markdown::config::AppConfig;
use print_to_markdown::convert::{
    convert_file_to_markdown_with_options, strip_repeating_headers_footers, ConversionError,
    ConversionOptions, ConversionStatus,
};
use print_to_markdown::logger::prune_old_logs;
use print_to_markdown::security::{sanitise_filename, validate_file_size, MAX_INPUT_BYTES};

fn temp_test_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("ptm-test-{label}-{nonce}"));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn build_minimal_pdf(text: Option<&str>) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => font_id,
        },
    });
    let content_bytes = match text {
        Some(t) => format!("BT /F1 12 Tf 72 720 Td ({t}) Tj ET").into_bytes(),
        None => Vec::new(),
    };
    let content_id = doc.add_object(Stream::new(dictionary! {}, content_bytes));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "Resources" => resources_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    let pages = dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    let _ = doc.save_to(&mut out);
    out
}

#[test]
fn sanitises_windows_reserved_and_invalid_filenames() {
    assert_eq!(sanitise_filename("CON"), "_CON");
    assert_eq!(sanitise_filename("nul.txt"), "_nul.txt");
    assert_eq!(sanitise_filename("COM1"), "_COM1");
    assert_eq!(sanitise_filename("lpt9"), "_lpt9");
    assert_eq!(sanitise_filename("a<b>c:d/e\\f|g?h*i"), "a_b_c_d_e_f_g_h_i");
    assert_eq!(sanitise_filename("   ...  "), "document");
}

#[test]
fn strips_repeating_running_headers_and_footers() {
    let pages = vec![
        "Acme Corp Confidential\nPage body alpha.\nPage 1 of 4".to_string(),
        "Acme Corp Confidential\nPage body beta.\nPage 2 of 4".to_string(),
        "Acme Corp Confidential\nPage body gamma.\nPage 3 of 4".to_string(),
        "Acme Corp Confidential\nPage body delta.\nPage 4 of 4".to_string(),
    ];
    let cleaned = strip_repeating_headers_footers(&pages);
    assert_eq!(cleaned.len(), 4);
    for (idx, body) in cleaned.iter().enumerate() {
        assert!(
            !body.contains("Acme Corp Confidential"),
            "Header not stripped on page {idx}: {body}"
        );
        assert!(
            !body.contains("of 4"),
            "Footer not stripped on page {idx}: {body}"
        );
    }
    assert!(cleaned[0].contains("Page body alpha."));
}

#[test]
fn prunes_logs_strictly_older_than_two_days() {
    let dir = temp_test_dir("logs");
    let files = [
        "print-to-markdown-2026-12-21.log", // delete
        "print-to-markdown-2026-12-22.log", // delete
        "print-to-markdown-2026-12-23.log", // keep (cutoff boundary)
        "print-to-markdown-2026-12-24.log", // keep
        "print-to-markdown-2026-12-25.log", // keep
        "unrelated.txt",                    // keep
    ];
    for name in files {
        let _ = File::create(dir.join(name));
    }
    let today = NaiveDate::from_ymd_opt(2026, 12, 25).expect("valid date");
    let deleted = prune_old_logs(&dir, today, 2).expect("prune ok");
    assert_eq!(deleted, 2);
    assert!(!dir.join("print-to-markdown-2026-12-21.log").exists());
    assert!(!dir.join("print-to-markdown-2026-12-22.log").exists());
    assert!(dir.join("print-to-markdown-2026-12-23.log").exists());
    assert!(dir.join("unrelated.txt").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_oversized_input_file() {
    let dir = temp_test_dir("oversize");
    let path = dir.join("tiny.pdf");
    fs::write(&path, b"1234567890").expect("write ok");
    let err = validate_file_size(&path, 5);
    assert!(err.is_err());
    assert!(validate_file_size(&path, MAX_INPUT_BYTES).is_ok());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn converts_valid_pdf_and_detects_empty_scanned_pdf() {
    let dir = temp_test_dir("pdf");

    let text_pdf = dir.join("hello.pdf");
    fs::write(
        &text_pdf,
        build_minimal_pdf(Some("Hello Print to Markdown")),
    )
    .expect("write pdf");
    let res = convert_file_to_markdown_with_options(&text_pdf, &ConversionOptions::default())
        .expect("convert ok");
    assert!(res.markdown.contains("title: \"hello\""));
    assert!(res.markdown.contains("Hello Print to Markdown"));

    let empty_pdf = dir.join("scanned.pdf");
    fs::write(&empty_pdf, build_minimal_pdf(None)).expect("write empty pdf");
    let scanned_res =
        convert_file_to_markdown_with_options(&empty_pdf, &ConversionOptions::default())
            .expect("empty pdf converts with note");
    assert!(matches!(
        scanned_res.status,
        ConversionStatus::ScannedWarning(_)
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn converts_eml_with_headers_and_body() {
    let dir = temp_test_dir("eml");
    let eml_path = dir.join("sample.eml");
    let raw = "From: Alice <alice@example.com>\r\n\
To: Bob <bob@example.com>\r\n\
Subject: Status Update\r\n\
Date: Fri, 25 Dec 2026 10:00:00 +0200\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Everything is on track.\r\n";
    let mut f = File::create(&eml_path).expect("create eml");
    f.write_all(raw.as_bytes()).expect("write eml");

    let res = convert_file_to_markdown_with_options(&eml_path, &ConversionOptions::default())
        .expect("eml convert ok");
    assert!(res.markdown.contains("# Status Update"));
    assert!(res.markdown.contains("alice@example.com"));
    assert!(res.markdown.contains("Everything is on track."));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn remembers_custom_output_folder_preference() {
    let dir = temp_test_dir("cfg");
    let custom = dir.join("custom");
    let source = dir.join("source");
    fs::create_dir_all(&custom).expect("mkdir custom");
    fs::create_dir_all(&source).expect("mkdir source");

    let mut cfg = AppConfig {
        remembered_output_dir: Some(custom.clone()),
        prefer_remembered_folder: false,
        ..Default::default()
    };
    assert_eq!(cfg.resolve_output_dir(Some(&source)).suggested_dir, source);

    cfg.prefer_remembered_folder = true;
    assert_eq!(cfg.resolve_output_dir(Some(&source)).suggested_dir, custom);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_unsupported_extension() {
    let dir = temp_test_dir("unsup");
    let path = dir.join("notes.bin");
    fs::write(&path, b"binary").expect("write");
    let err = convert_file_to_markdown_with_options(&path, &ConversionOptions::default());
    assert!(matches!(err, Err(ConversionError::UnsupportedFormat(_))));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn recognises_common_image_extensions_for_ocr() {
    use print_to_markdown::SupportedFormat;
    for ext in [
        "png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "gif", "PNG", "JPG",
    ] {
        let p = PathBuf::from(format!("sample.{ext}"));
        assert_eq!(SupportedFormat::from_path(&p), Some(SupportedFormat::Image));
    }
}

#[test]
fn compares_instance_semver_correctly() {
    use print_to_markdown::instance::{compare_versions, VersionRelation};
    assert_eq!(compare_versions("0.2.0", "0.1.9"), VersionRelation::Newer);
    assert_eq!(compare_versions("v0.1.1", "0.1.0"), VersionRelation::Newer);
    assert_eq!(compare_versions("0.1.0", "0.1.0"), VersionRelation::Same);
    assert_eq!(compare_versions("0.1.0", "0.2.0"), VersionRelation::Older);
}

#[test]
fn rejects_encrypted_pdf_without_password() {
    let dir = temp_test_dir("encrypted");
    let path = dir.join("locked.pdf");

    let mut doc = Document::load_mem(&build_minimal_pdf(Some("Secret content"))).expect("load ok");
    let encrypt_id = doc.add_object(dictionary! {
        "Filter" => "Standard",
        "V" => 2,
        "R" => 3,
        "Length" => 128,
        "P" => -3904,
        "O" => Object::String(vec![0u8; 32], lopdf::StringFormat::Literal),
        "U" => Object::String(vec![0u8; 32], lopdf::StringFormat::Literal),
    });
    doc.trailer.set("Encrypt", encrypt_id);
    doc.trailer.set(
        "ID",
        vec![
            Object::String(vec![1u8; 16], lopdf::StringFormat::Literal),
            Object::String(vec![1u8; 16], lopdf::StringFormat::Literal),
        ],
    );

    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save ok");
    fs::write(&path, out).expect("write locked pdf");

    let err = convert_file_to_markdown_with_options(&path, &ConversionOptions::default());
    assert!(
        matches!(
            err,
            Err(ConversionError::PasswordRequired) | Err(ConversionError::InvalidPassword)
        ),
        "expected encrypted PDF rejection, got: {err:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_pdf_exceeding_max_pages() {
    use print_to_markdown::security::{SecurityError, MAX_PAGES};

    let dir = temp_test_dir("maxpages");
    let path = dir.join("many.pdf");

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(MAX_PAGES + 1);
    for _ in 0..=MAX_PAGES {
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(Object::Reference(page_id));
    }
    let pages = dictionary! {
        "Type" => "Pages",
        "Kids" => kids,
        "Count" => (MAX_PAGES + 1) as i64,
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save ok");
    fs::write(&path, out).expect("write many-page pdf");

    let err = convert_file_to_markdown_with_options(&path, &ConversionOptions::default());
    assert!(
        matches!(
            err,
            Err(ConversionError::Security(
                SecurityError::TooManyPages { .. }
            ))
        ),
        "expected TooManyPages error, got: {err:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
