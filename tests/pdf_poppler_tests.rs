use std::fs;
use std::path::Path;

use copinote::app::{App, Focus, RightPanelView};
use copinote::command::handlers::execute_raw;
use copinote::config::Config;
use copinote::domain::{NormalizedRect, Underline};
use copinote::pdf::cache::{get_or_extract_bboxes, get_or_render_page};
use copinote::pdf::overlay::{apply_underlines, color_from_name};
use copinote::pdf::poppler::{PopplerBackend, parse_bbox_layout_xml, parse_pdfinfo_pages};
use copinote::pdf::PdfBackend;
use copinote::storage::Repository;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, Rgba, RgbaImage};
use tempfile::TempDir;

/// Generates a minimal, valid 2-page PDF 1.4 document with selectable Helvetica text.
fn build_minimal_two_page_pdf() -> Vec<u8> {
    let mut pdf = Vec::new();
    let mut offsets = vec![0usize];

    pdf.extend_from_slice(b"%PDF-1.4\n");

    let push_obj = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, id: usize, body: &str| {
        offs.push(buf.len());
        buf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    push_obj(
        &mut pdf,
        &mut offsets,
        1,
        "<< /Type /Catalog /Pages 2 0 R >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        2,
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        3,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 5 0 R /Resources << /Font << /F1 7 0 R >> >> >>",
    );
    push_obj(
        &mut pdf,
        &mut offsets,
        4,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >> >>",
    );

    let s1 = "BT /F1 18 Tf 72 700 Td (Hello Copinote Page One) Tj ET";
    push_obj(
        &mut pdf,
        &mut offsets,
        5,
        &format!("<< /Length {} >>\nstream\n{s1}\nendstream", s1.len()),
    );

    let s2 = "BT /F1 18 Tf 72 700 Td (Second Page Sample Text) Tj ET";
    push_obj(
        &mut pdf,
        &mut offsets,
        6,
        &format!("<< /Length {} >>\nstream\n{s2}\nendstream", s2.len()),
    );

    push_obj(
        &mut pdf,
        &mut offsets,
        7,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );

    let xref_pos = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", offsets.len()).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets[1..] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    pdf
}

#[test]
fn parses_pdfinfo_page_counts() {
    let sample = "Title: Demo\nPages:          14\nEncrypted:      no\n";
    assert_eq!(parse_pdfinfo_pages(sample).unwrap(), 14);
    assert!(parse_pdfinfo_pages("Title: No pages here\n").is_err());
    assert!(parse_pdfinfo_pages("Pages: 0\n").is_err());
}

#[test]
fn parses_bbox_layout_xml_including_scanned_page() {
    let xml = r#"<!DOCTYPE html>
<html><body><doc>
  <page width="600" height="800">
    <flow><block xMin="60" yMin="80" xMax="540" yMax="100">
      <line xMin="60" yMin="80" xMax="540" yMax="100">
        <word xMin="60" yMin="80" xMax="120" yMax="100">Hello</word>
        <word xMin="150" yMin="80" xMax="240" yMax="100">A&amp;B</word>
      </line>
    </block></flow>
  </page>
  <page width="600" height="800">
  </page>
</doc></body></html>"#;

    let pages = parse_bbox_layout_xml(xml).unwrap();
    assert_eq!(pages.len(), 2);

    let p1 = &pages[0];
    assert_eq!(p1.page, 1);
    assert!(!p1.is_scanned());
    assert_eq!(p1.lines.len(), 1);
    assert_eq!(p1.lines[0].joined_text(), "Hello A&B");
    let first_word = &p1.lines[0].words[0];
    assert!((first_word.rect.x0 - 0.1).abs() < 1e-6);
    assert!((first_word.rect.y0 - 0.1).abs() < 1e-6);
    assert!((first_word.rect.x1 - 0.2).abs() < 1e-6);
    assert!((first_word.rect.y1 - 0.125).abs() < 1e-6);

    let p2 = &pages[1];
    assert_eq!(p2.page, 2);
    assert!(p2.is_scanned());
}

#[test]
fn overlay_draws_underline_pixels_at_scaled_coordinates() {
    let white = Rgba([255, 255, 255, 255]);
    let base = DynamicImage::ImageRgba8(RgbaImage::from_pixel(200, 100, white));
    let rect = NormalizedRect::new(0.1, 0.2, 0.5, 0.4).unwrap();
    let ul = Underline::new(1, vec![rect], "sample", "cyan", None).unwrap();

    let composited = apply_underlines(&base, &[&ul], None).to_rgba8();
    // x in 20..=100, y around 40.
    assert_eq!(*composited.get_pixel(50, 40), color_from_name("cyan"));
    // Unrelated pixel stays white.
    assert_eq!(*composited.get_pixel(10, 10), white);
    assert_eq!(*composited.get_pixel(150, 40), white);

    // Active underline uses bright orange highlight.
    let active = apply_underlines(&base, &[&ul], Some(&ul.id)).to_rgba8();
    assert_eq!(*active.get_pixel(50, 40), Rgba([255, 110, 0, 255]));
    assert_eq!(*active.get_pixel(50, 42), Rgba([255, 110, 0, 255]));
}

#[test]
fn poppler_smoke_test_and_app_open_flow() {
    if !PopplerBackend::probe_tools().all_present() {
        eprintln!("Skipping Poppler smoke test: tools missing");
        return;
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("sample.pdf");
    fs::write(&pdf_path, build_minimal_two_page_pdf()).unwrap();

    let backend = PopplerBackend::new();
    assert_eq!(backend.page_count(&pdf_path).unwrap(), 2);

    let cache_dir = dir.path().join("cache");
    let png = get_or_render_page(&backend, &pdf_path, &cache_dir, 1, 72).unwrap();
    assert!(Path::new(&png).exists());

    let bboxes = get_or_extract_bboxes(&backend, &pdf_path, &cache_dir).unwrap();
    assert_eq!(bboxes.len(), 2);
    assert!(!bboxes[0].is_scanned());
    assert!(bboxes[0].lines[0].joined_text().contains("Copinote"));

    // End-to-end /open command inside App creates DOM, renders image, and supports page navigation.
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Reading", "").unwrap();
    let mut app = App::new(repo).unwrap();

    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    assert_eq!(app.focus, Focus::RightPanel);
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));

    let viewer = app.pdf_viewer.as_ref().expect("pdf viewer initialized");
    assert_eq!(viewer.page_count, 2);
    assert_eq!(viewer.current_page, 1);
    assert!(viewer.protocol.is_some());
    assert!(viewer.last_error.is_none());

    // Advance to page 2 with j.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);

    // Clamp at page 2.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);

    // Jump back to page 1 with gg.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);

    // Re-opening the same PDF reuses existing DOM (no duplicate created).
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    assert_eq!(app.repo().list_doms("reading").unwrap().len(), 1);
}
