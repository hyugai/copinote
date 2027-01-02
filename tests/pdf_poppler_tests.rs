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
    // All underlines render in red (x in 20..=100, y around 40).
    assert_eq!(*composited.get_pixel(50, 40), color_from_name("red"));
    // Unrelated pixel stays white.
    assert_eq!(*composited.get_pixel(10, 10), white);
    assert_eq!(*composited.get_pixel(150, 40), white);

    // Active underline uses brighter thicker red.
    let active = apply_underlines(&base, &[&ul], Some(&ul.id)).to_rgba8();
    assert_eq!(*active.get_pixel(50, 40), Rgba([255, 50, 50, 255]));
    assert_eq!(*active.get_pixel(50, 42), Rgba([255, 50, 50, 255]));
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
    assert!(viewer.protocol.is_some() || viewer.composited_image.is_some());
    assert!(viewer.last_error.is_none());

    // Advance to page 2 with j.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);

    // Clamp at page 2.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);

    // gg is disabled in read-only PDF view; Up returns to page 1.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    app.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);

    // Re-opening the same PDF reuses existing DOM (no duplicate created).
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    assert_eq!(app.repo().list_doms("reading").unwrap().len(), 1);
}

#[test]
fn protocol_override_crop_math_and_text_fallback_guard() {
    use copinote::app::{
        PdfDisplayMode, crop_fit_width_slice, parse_font_size, parse_image_protocol,
    };
    use copinote::pdf::cache::DEFAULT_RENDER_DPI;
    use copinote::ui;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui_image::picker::{Picker, ProtocolType};

    assert_eq!(DEFAULT_RENDER_DPI, 200);
    assert_eq!(parse_image_protocol("sixel"), Some(ProtocolType::Sixel));
    assert_eq!(parse_image_protocol("KITTY"), Some(ProtocolType::Kitty));
    assert_eq!(parse_image_protocol("iterm2"), Some(ProtocolType::Iterm2));
    assert_eq!(
        parse_image_protocol("halfblocks"),
        Some(ProtocolType::Halfblocks)
    );
    assert_eq!(parse_image_protocol("unknown"), None);
    assert_eq!(parse_font_size("10x20"), Some((10, 20)));
    assert_eq!(parse_font_size("0x16"), None);

    // Fit-Width 100% keeps full image width and computes scrollable vertical slice.
    let (cx, cy, cw, ch, max_y) = crop_fit_width_slice(1600, 2200, 800, 600, 100, 9999);
    assert_eq!((cx, cw, ch, max_y, cy), (0, 1600, 1200, 1000, 1000));

    // Zoom 200% centers a half-width crop.
    let (zx, _zy, zw, zh, _zmax) = crop_fit_width_slice(1600, 2200, 800, 600, 200, 0);
    assert_eq!((zx, zw, zh), (400, 800, 600));

    let poppler = PopplerBackend::probe_tools();
    if !poppler.all_present() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("readable.pdf");
    fs::write(&pdf_path, build_minimal_two_page_pdf()).unwrap();

    // B+guard: Halfblocks + text page auto-switches to Text fallback.
    let repo_hb = Repository::init(Config::for_repo_root(dir.path().join("hb"))).unwrap();
    repo_hb.create_project("Notes", "").unwrap();
    let mut app_hb = App::new(repo_hb).unwrap();
    let mut hb_picker = Picker::from_fontsize((8, 16));
    hb_picker.set_protocol_type(ProtocolType::Halfblocks);
    app_hb.set_picker(hb_picker);
    execute_raw(&mut app_hb, &format!("/open {}", pdf_path.display()));
    {
        let viewer = app_hb.pdf_viewer.as_ref().unwrap();
        assert_eq!(viewer.display_mode, PdfDisplayMode::Text);
    }

    let mut terminal = Terminal::new(TestBackend::new(110, 26)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app_hb)).unwrap();
    let buf = terminal.backend().buffer();
    let mut screen = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            screen.push_str(buf[(x, y)].symbol());
        }
        screen.push('\n');
    }
    assert!(screen.contains("[TEXT]"));
    assert!(screen.contains("Copinote"));
    assert!(screen.contains("COPINOTE_IMAGE_PROTOCOL=sixel"));

    // t toggles between Text and Image; + adjusts zoom; Up/Down switches pages.
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
    assert_eq!(
        app_hb.pdf_viewer.as_ref().unwrap().display_mode,
        PdfDisplayMode::Image
    );
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
    assert_eq!(app_hb.pdf_viewer.as_ref().unwrap().zoom_pct, 125);
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(app_hb.pdf_viewer.as_ref().unwrap().current_page, 2);
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app_hb.pdf_viewer.as_ref().unwrap().current_page, 1);

    // w/b is a no-op in read-only PDF viewer mode and does not lazily load bboxes.
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    assert_eq!(app_hb.pdf_viewer.as_ref().unwrap().annotate.word_idx, 0);
    app_hb.handle_key_event(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
    assert_eq!(app_hb.pdf_viewer.as_ref().unwrap().annotate.word_idx, 0);

    // Sixel protocol opens in Image Fit-Width mode using icy_sixel.
    let repo_sx = Repository::init(Config::for_repo_root(dir.path().join("sx"))).unwrap();
    repo_sx.create_project("Notes", "").unwrap();
    let mut app_sx = App::new(repo_sx).unwrap();
    let mut sx_picker = Picker::from_fontsize((8, 16));
    sx_picker.set_protocol_type(ProtocolType::Sixel);
    app_sx.set_picker(sx_picker);
    execute_raw(&mut app_sx, &format!("/open {}", pdf_path.display()));
    assert_eq!(
        app_sx.pdf_viewer.as_ref().unwrap().display_mode,
        PdfDisplayMode::Image
    );
    assert_eq!(app_sx.cached_breadcrumb, app_sx.target_breadcrumb());
    terminal.draw(|frame| ui::render(frame, &mut app_sx)).unwrap();
    {
        let viewer = app_sx.pdf_viewer.as_ref().unwrap();
        assert!(matches!(
            viewer.protocol,
            Some(copinote::app::RenderedPageImage::FastSixel(_))
        ));
    }
    let buf_sx = terminal.backend().buffer();
    let mut screen_sx = String::new();
    for y in 0..buf_sx.area.height {
        for x in 0..buf_sx.area.width {
            screen_sx.push_str(buf_sx[(x, y)].symbol());
        }
        screen_sx.push('\n');
    }
    assert!(!screen_sx.contains("Proto:"));
    assert!(!screen_sx.contains("Opened '"));

    // w/b in read-only Sixel mode leaves current_bboxes unloaded and word_idx unchanged.
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    assert!(app_sx.pdf_viewer.as_ref().unwrap().current_bboxes.is_none());
    assert_eq!(app_sx.pdf_viewer.as_ref().unwrap().annotate.word_idx, 0);

    // Read-only PDF view shows NORMAL badge (not PANEL) and restricts extra movement keys.
    assert!(screen_sx.contains(" NORMAL "));
    assert!(!screen_sx.contains(" PANEL "));
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));
    app_sx.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
    assert_eq!(app_sx.pdf_viewer.as_ref().unwrap().current_page, 1);

    app_sx.pdf_viewer.as_mut().unwrap().invalidate_protocol_cache();
    assert!(app_sx.pdf_viewer.as_ref().unwrap().protocol_cache.is_empty());
}

#[test]
fn fast_sixel_encoder_preserves_colors_and_tmux_passthrough() {
    use copinote::pdf::sixel::{FastSixel, encode_rgb8_fast_sixel, parse_tmux_passthrough};
    use image::{DynamicImage, Rgb, RgbImage};
    use ratatui::layout::Rect;

    // 100x6 solid navy blue block preserves true adaptive color (not snapped to neon accents).
    let mut navy = Vec::with_capacity(100 * 6 * 3);
    for _ in 0..(100 * 6) {
        navy.extend_from_slice(&[20u8, 40u8, 100u8]);
    }
    let raw = encode_rgb8_fast_sixel(&navy, 100, 6, false);
    assert!(raw.starts_with("\x1bP"));
    assert!(raw.ends_with("\x1b\\"));
    // Verify `icy_sixel` emits navy percentages (~6-8, ~15-16, ~38-39) rather than neon accents.
    let palette_part = raw
        .split_once("#0;2;")
        .and_then(|(_, rest)| rest.split_once('#'))
        .map(|(rgb, _)| rgb)
        .expect("expected palette definition #0;2;r;g;b");
    let comps: Vec<u32> = palette_part
        .split(';')
        .map(|s| s.parse::<u32>().unwrap())
        .collect();
    assert_eq!(comps.len(), 3, "unexpected palette: {palette_part}");
    assert!(comps[0] <= 12 && comps[1] <= 22 && (34..=44).contains(&comps[2]), "got {comps:?}");

    let wrapped = encode_rgb8_fast_sixel(&navy, 100, 6, true);
    assert!(wrapped.starts_with("\x1bPtmux;\x1b\x1bP"));
    assert!(wrapped.ends_with("\x1b\x1b\\\x1b\\"));

    assert!(!parse_tmux_passthrough("0"));
    assert!(!parse_tmux_passthrough("false"));
    assert!(parse_tmux_passthrough("1"));
    assert!(parse_tmux_passthrough("true"));

    // Band height is clamped to a multiple of 6 pixels so Sixel never overflows pane bounds.
    let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(80, 100, Rgb([255, 255, 255])));
    let sixel = FastSixel::from_image(&img, Rect::new(0, 0, 10, 5), (8, 16), false);
    assert!(sixel.area.height <= 5);
    assert!(sixel.data.starts_with("\x1bP"));
    assert!(sixel.data.ends_with("\x1b\\"));
}

#[test]
fn lazy_per_page_bboxes_cache_and_legacy_migration() {
    use copinote::pdf::cache::{
        get_or_extract_page_bboxes, page_bboxes_json_path,
    };

    let poppler = PopplerBackend::probe_tools();
    if !poppler.all_present() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("lazy.pdf");
    fs::write(&pdf_path, build_minimal_two_page_pdf()).unwrap();

    // Extracting page 1 writes per-page JSON files and returns only page 1.
    let cache_dir = dir.path().join("cache_new");
    let backend = PopplerBackend::new();
    let p1 = get_or_extract_page_bboxes(&backend, &pdf_path, &cache_dir, 1)
        .unwrap()
        .expect("page 1 bboxes");
    assert_eq!(p1.page, 1);
    assert!(page_bboxes_json_path(&cache_dir, 1).exists());
    assert!(page_bboxes_json_path(&cache_dir, 2).exists());
    assert!(!cache_dir.join("bboxes.json").exists());

    // Legacy monolithic bboxes.json migrates automatically into per-page files.
    let legacy_cache = dir.path().join("cache_legacy");
    let all = get_or_extract_bboxes(&backend, &pdf_path, &legacy_cache).unwrap();
    assert_eq!(all.len(), 2);
    assert!(legacy_cache.join("bboxes.json").exists());
    assert!(!page_bboxes_json_path(&legacy_cache, 2).exists());
    let p2 = get_or_extract_page_bboxes(&backend, &pdf_path, &legacy_cache, 2)
        .unwrap()
        .expect("page 2 migrated");
    assert_eq!(p2.page, 2);
    assert!(page_bboxes_json_path(&legacy_cache, 2).exists());

    // In Sixel Image mode, /open leaves current_bboxes None; t loads lazily and frees on return.
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Books", "").unwrap();
    let mut app = App::new(repo).unwrap();
    let mut sx = ratatui_image::picker::Picker::from_fontsize((8, 16));
    sx.set_protocol_type(ratatui_image::picker::ProtocolType::Sixel);
    app.set_picker(sx);

    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    assert!(app.pdf_viewer.as_ref().unwrap().current_bboxes.is_none());

    app.handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(app.pdf_viewer.as_ref().unwrap().current_bboxes.is_some());
    assert_eq!(
        app.pdf_viewer
            .as_ref()
            .unwrap()
            .current_bboxes
            .as_ref()
            .unwrap()
            .page,
        1
    );

    app.handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
    assert!(app.pdf_viewer.as_ref().unwrap().current_bboxes.is_none());
}

#[test]
fn outline_extraction_and_enter_on_chapter_jumps_to_pdf_page() {
    use copinote::domain::{parse_chapter_frontmatter_page, resolve_chapter_page};
    use copinote::pdf::poppler::parse_pdftohtml_outline_xml;

    let xml = r#"<pdf2xml>
<outline>
<item page="4">Table of Contents</item>
<item page="13">Part 1: Foundations</item>
<outline>
<item page="14">1: Intro</item>
<item page="20">2: Architecture</item>
</outline>
</outline>
</pdf2xml>"#;

    let entries = parse_pdftohtml_outline_xml(xml);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].title, "Table of Contents");
    assert_eq!(entries[0].page, 4);
    assert_eq!(entries[1].title, "Part 1: Foundations");
    assert_eq!(entries[1].page, 13);
    assert_eq!(entries[1].children.len(), 2);
    assert_eq!(entries[1].children[1].title, "2: Architecture");
    assert_eq!(entries[1].children[1].page, 20);

    // Chapter page resolution prefers YAML frontmatter, then underline citation link.
    let with_fm = "---\npage: 14\n---\n\n# 1: Intro\n";
    assert_eq!(parse_chapter_frontmatter_page(with_fm), Some(14));
    assert_eq!(resolve_chapter_page(with_fm, None), Some(14));
    let with_link = "# Notes\n> quote\n> — [p.2](copinote://ul/ul_abc)\n";
    assert_eq!(parse_chapter_frontmatter_page(with_link), None);
    assert_eq!(resolve_chapter_page(with_link, None), Some(2));

    let poppler = PopplerBackend::probe_tools();
    if !poppler.all_present() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("book.pdf");
    fs::write(&pdf_path, build_minimal_two_page_pdf()).unwrap();

    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Study", "").unwrap();
    let dom = repo
        .create_dom_from_pdf("study", "Book", &pdf_path, 2)
        .unwrap();
    let ch = repo
        .create_chapter_with_outline(
            "study",
            &dom.slug,
            "Chapter Two",
            Some(2),
            &["Sub A".to_owned()],
        )
        .unwrap();
    let saved_md = repo.load_chapter("study", &dom.slug, &ch.rel_path).unwrap();
    assert_eq!(saved_md, "---\npage: 2\n---\n\n# Chapter Two\n");

    let mut app = App::new(repo).unwrap();
    app.expand_dom("study", &dom.slug);
    app.reload_tree().unwrap();
    app.select_chapter("study", &dom.slug, &ch.rel_path);
    assert_eq!(app.right_panel, RightPanelView::Hidden);

    // Enter on chapter opens the PDF right at page 2 while leaving Browser on the left.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert!(app.has_open_pdf());
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert!(!app.show_floating_browser);
    assert_eq!(app.focus, Focus::RightPanel);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    assert!(matches!(
        app.selected_entity(),
        Some(copinote::app::EntityRef::Chapter { rel_path, .. }) if rel_path == ch.rel_path
    ));
}

#[test]
fn auto_parse_chapters_with_sections_subsections_and_paragraphs() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use copinote::app::EntityRef;
    use copinote::pdf::cache::outline_json_path;
    use copinote::pdf::poppler::split_pdftotext_pages;
    use copinote::pdf::{OutlineEntry, PageBBoxes, PdfResult};

    // Unit check for form-feed splitting.
    let split = split_pdftotext_pages("Page one\nline two\x0cPage two\x0c");
    assert_eq!(split.len(), 2);
    assert!(split[0].contains("Page one"));
    assert!(split[1].contains("Page two"));

    struct OutlineStubBackend {
        with_outline: bool,
    }

    impl PdfBackend for OutlineStubBackend {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(4)
        }

        fn render_page(
            &self,
            _pdf_path: &Path,
            _page: usize,
            _dpi: u16,
            out_png: &Path,
        ) -> PdfResult<PathBuf> {
            if let Some(parent) = out_png.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
                32,
                32,
                Rgba([255, 255, 255, 255]),
            ));
            img.save(out_png).unwrap();
            Ok(out_png.to_path_buf())
        }

        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }

        fn extract_outline(&self, _pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
            if !self.with_outline {
                return Ok(Vec::new());
            }
            Ok(vec![
                OutlineEntry {
                    title: "Intro".to_owned(),
                    page: 1,
                    children: vec![OutlineEntry {
                        title: "Background".to_owned(),
                        page: 1,
                        children: vec![OutlineEntry {
                            title: "History".to_owned(),
                            page: 2,
                            children: Vec::new(),
                        }],
                    }],
                },
                OutlineEntry {
                    title: "Deep Dive".to_owned(),
                    page: 3,
                    children: Vec::new(),
                },
            ])
        }

        fn extract_page_texts(&self, _pdf_path: &Path) -> PdfResult<Vec<String>> {
            Ok(vec![
                "Intro\n\nOverview paragraph\nwraps cleanly.\n\nBackground\n\nFirst background paragraph.\n".to_owned(),
                "History\n\nHistorical context line one\nline two.\n\nSecond paragraph.\n".to_owned(),
                "Deep Dive\n\nCore algorithm description.\n".to_owned(),
                "Closing deep dive remarks.\n".to_owned(),
            ])
        }
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("guide.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();

    // Pre-existing DOM with an underline on page 3, no chapters yet.
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Docs", "").unwrap();
    let dom = repo.create_dom_from_pdf("docs", "Guide", &pdf_path, 4).unwrap();
    let ul = Underline::new(
        3,
        vec![NormalizedRect::new(0.1, 0.2, 0.8, 0.24).unwrap()],
        "Core algorithm description.",
        "yellow",
        None,
    )
    .unwrap();
    let ul_id = ul.id.clone();
    let mut ann = repo.load_annotations("docs", &dom.slug).unwrap();
    ann.add(ul);
    repo.save_annotations("docs", &dom.slug, &ann).unwrap();

    let cache_dir = repo.dom_cache_dir("docs", &dom.slug);
    assert!(!outline_json_path(&cache_dir).exists());

    let mut app = App::with_pdf_backend(repo, Arc::new(OutlineStubBackend { with_outline: true }))
        .unwrap();
    app.open_dom_pdf("docs", &dom.slug);

    // `/open` eagerly parsed the PDF into separate nested chapter/section Markdown files.
    assert!(outline_json_path(&cache_dir).exists());
    let updated_dom = app.repo().load_dom("docs", &dom.slug).unwrap();
    assert_eq!(
        updated_dom.chapters,
        vec![
            "chapters/intro.md",
            "chapters/intro/background.md",
            "chapters/intro/background/history.md",
            "chapters/deep-dive.md",
        ]
    );

    let intro_md = app
        .repo()
        .load_chapter("docs", &dom.slug, "chapters/intro.md")
        .unwrap();
    assert_eq!(intro_md, "---\npage: 1\n---\n\n# Intro\n");
    assert!(!intro_md.contains("Overview paragraph"));
    assert!(!intro_md.contains("Paragraph annotation."));
    assert!(!intro_md.contains("## Background"));

    let bg_md = app
        .repo()
        .load_chapter("docs", &dom.slug, "chapters/intro/background.md")
        .unwrap();
    assert_eq!(bg_md, "---\npage: 1\n---\n\n# Background\n");

    let hist_md = app
        .repo()
        .load_chapter("docs", &dom.slug, "chapters/intro/background/history.md")
        .unwrap();
    assert_eq!(hist_md, "---\npage: 2\n---\n\n# History\n");

    let deep_md = app
        .repo()
        .load_chapter("docs", &dom.slug, "chapters/deep-dive.md")
        .unwrap();
    assert!(deep_md.contains("page: 3"));
    assert!(deep_md.contains("# Deep Dive"));
    assert!(deep_md.contains("> Core algorithm description."));
    assert!(!deep_md.contains("Closing deep dive remarks."));
    assert!(!deep_md.contains("copinote://ul/"));
    assert!(!deep_md.contains("[p.3]"));
    let _ = ul_id;

    // Collapsed nested children leave only the 2 top-level Chapter nodes visible initially.
    let chapter_count = app
        .nodes
        .iter()
        .filter(|n| matches!(&n.entity, EntityRef::Chapter { .. }))
        .count();
    assert_eq!(chapter_count, 2);

    // Re-running `/open` is idempotent and does not overwrite user edits.
    let custom_note = format!("{intro_md}\nMy custom note.\n");
    app.repo()
        .save_chapter("docs", &dom.slug, "chapters/intro.md", &custom_note)
        .unwrap();
    app.open_dom_pdf("docs", &dom.slug);
    let after_reopen = app.repo().load_dom("docs", &dom.slug).unwrap();
    assert_eq!(after_reopen.chapters.len(), 4);
    let reloaded_intro = app
        .repo()
        .load_chapter("docs", &dom.slug, "chapters/intro.md")
        .unwrap();
    assert!(reloaded_intro.contains("My custom note."));

    // PDF without outline bookmarks falls back to a single structured chapter on `/pdf`.
    let no_outline_pdf = dir.path().join("notes.pdf");
    fs::write(&no_outline_pdf, b"%PDF-1.4 no-outline").unwrap();
    let repo2 = Repository::init(Config::for_repo_root(dir.path().join("repo2"))).unwrap();
    repo2.create_project("Inbox", "").unwrap();
    let mut app2 = App::with_pdf_backend(
        repo2,
        Arc::new(OutlineStubBackend {
            with_outline: false,
        }),
    )
    .unwrap();
    app2.reload_tree().unwrap();
    let (_, dom_slug, created) = app2
        .import_pdf_to_dom(no_outline_pdf.to_str().unwrap())
        .unwrap();
    assert_eq!(created, 1);
    let dom2 = app2.repo().load_dom("inbox", &dom_slug).unwrap();
    assert_eq!(dom2.chapters.len(), 1);
    let fallback_md = app2
        .repo()
        .load_chapter("inbox", &dom_slug, &dom2.chapters[0])
        .unwrap();
    assert_eq!(dom2.chapters[0], "chapters/main.md");
    assert_eq!(fallback_md, "---\npage: 1\n---\n\n# main\n");
    assert!(!fallback_md.contains("Overview paragraph"));
    assert!(!fallback_md.contains("Closing deep dive remarks."));
}

#[test]
fn deep_outline_creates_nested_separate_notes_with_unique_slugs_and_unwraps_containers() {
    use copinote::app::extract_chapter_entries;
    use copinote::pdf::{OutlineEntry, PageBBoxes, PdfBackend, PdfResult};
    use image::{DynamicImage, Rgba, RgbaImage};
    use std::path::PathBuf;
    use std::sync::Arc;

    struct NestedStubBackend;
    impl PdfBackend for NestedStubBackend {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(6)
        }
        fn render_page(
            &self,
            _pdf_path: &Path,
            _page: usize,
            _dpi: u16,
            out_png: &Path,
        ) -> PdfResult<PathBuf> {
            if let Some(p) = out_png.parent() {
                fs::create_dir_all(p).unwrap();
            }
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 255])))
                .save(out_png)
                .unwrap();
            Ok(out_png.to_path_buf())
        }
        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }
        fn extract_outline(&self, _pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
            Ok(vec![
                OutlineEntry {
                    title: "Volume 1: Foundations".to_owned(),
                    page: 1,
                    children: vec![OutlineEntry {
                        title: "Unit 1: Basics".to_owned(),
                        page: 1,
                        children: vec![OutlineEntry {
                            title: "Chapter 1: Atoms".to_owned(),
                            page: 2,
                            children: vec![OutlineEntry {
                                title: "Summary".to_owned(),
                                page: 3,
                                children: Vec::new(),
                            }],
                        }],
                    }],
                },
                OutlineEntry {
                    title: "Module 2: Bonds".to_owned(),
                    page: 4,
                    children: vec![OutlineEntry {
                        title: "Chapter 2: Covalent".to_owned(),
                        page: 4,
                        children: vec![OutlineEntry {
                            title: "Summary".to_owned(),
                            page: 5,
                            children: Vec::new(),
                        }],
                    }],
                },
            ])
        }
    }

    let outline = NestedStubBackend.extract_outline(Path::new("x.pdf")).unwrap();
    let sections = extract_chapter_entries(&outline);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].title, "Chapter 1: Atoms");
    assert_eq!(sections[1].title, "Chapter 2: Covalent");

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("chem.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Chem", "").unwrap();
    let dom = repo.create_dom_from_pdf("chem", "Chem", &pdf_path, 6).unwrap();
    let mut anns = repo.load_annotations("chem", &dom.slug).unwrap();
    anns.add(
        Underline::new(
            3,
            vec![NormalizedRect::new(0.1, 0.2, 0.5, 0.25).unwrap()],
            "Atomic summary quote",
            "red",
            None,
        )
        .unwrap(),
    );
    anns.add(
        Underline::new(
            5,
            vec![NormalizedRect::new(0.1, 0.3, 0.5, 0.35).unwrap()],
            "Covalent summary quote",
            "red",
            None,
        )
        .unwrap(),
    );
    repo.save_annotations("chem", &dom.slug, &anns).unwrap();

    let app = App::with_pdf_backend(repo, Arc::new(NestedStubBackend)).unwrap();
    app.auto_parse_pdf_chapters("chem", &dom.slug);
    let parsed = app.repo().load_dom("chem", &dom.slug).unwrap();
    assert_eq!(
        parsed.chapters,
        vec![
            "chapters/chapter-1-atoms.md",
            "chapters/chapter-1-atoms/summary.md",
            "chapters/chapter-2-covalent.md",
            "chapters/chapter-2-covalent/summary.md",
        ]
    );

    let ch1 = app
        .repo()
        .load_chapter("chem", &dom.slug, "chapters/chapter-1-atoms.md")
        .unwrap();
    assert_eq!(ch1, "---\npage: 2\n---\n\n# Chapter 1: Atoms\n");

    let ch1_sum = app
        .repo()
        .load_chapter("chem", &dom.slug, "chapters/chapter-1-atoms/summary.md")
        .unwrap();
    assert!(ch1_sum.contains("page: 3"));
    assert!(ch1_sum.contains("> Atomic summary quote"));
    assert!(!ch1_sum.contains("Covalent summary quote"));

    let ch2_sum = app
        .repo()
        .load_chapter("chem", &dom.slug, "chapters/chapter-2-covalent/summary.md")
        .unwrap();
    assert!(ch2_sum.contains("page: 5"));
    assert!(ch2_sum.contains("> Covalent summary quote"));
    assert!(!ch2_sum.contains("Atomic summary quote"));
}

#[test]
fn unwraps_part_containers_and_filters_front_matter() {
    use copinote::app::extract_chapter_entries;
    use copinote::pdf::OutlineEntry;

    let outline = vec![
        OutlineEntry {
            title: "Table of Contents".to_owned(),
            page: 4,
            children: Vec::new(),
        },
        OutlineEntry {
            title: "About this edition".to_owned(),
            page: 8,
            children: Vec::new(),
        },
        OutlineEntry {
            title: "About the author".to_owned(),
            page: 9,
            children: Vec::new(),
        },
        OutlineEntry {
            title: "0: About the book".to_owned(),
            page: 10,
            children: Vec::new(),
        },
        OutlineEntry {
            title: "Part 1: The big picture stuff".to_owned(),
            page: 13,
            children: vec![
                OutlineEntry {
                    title: "1: Containers from 30,000 feet".to_owned(),
                    page: 14,
                    children: vec![OutlineEntry {
                        title: "The bad old days".to_owned(),
                        page: 14,
                        children: Vec::new(),
                    }],
                },
                OutlineEntry {
                    title: "2: Standards".to_owned(),
                    page: 20,
                    children: Vec::new(),
                },
            ],
        },
        OutlineEntry {
            title: "Part 2: The technical stuff".to_owned(),
            page: 42,
            children: vec![
                OutlineEntry {
                    title: "5: The Docker Engine".to_owned(),
                    page: 43,
                    children: Vec::new(),
                },
                OutlineEntry {
                    title: "Terminology".to_owned(),
                    page: 273,
                    children: Vec::new(),
                },
            ],
        },
        OutlineEntry {
            title: "Index".to_owned(),
            page: 278,
            children: Vec::new(),
        },
    ];

    let chapters = extract_chapter_entries(&outline);
    let titles: Vec<&str> = chapters.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(
        titles,
        vec![
            "0: About the book",
            "1: Containers from 30,000 feet",
            "2: Standards",
            "5: The Docker Engine",
            "Terminology",
        ]
    );
    assert_eq!(chapters[1].page, 14);
    assert_eq!(chapters[1].children.len(), 1);
    assert_eq!(chapters[1].children[0].title, "The bad old days");
}

#[test]
fn embedded_pdf_annotations_coord_math_color_and_idempotent_import() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use copinote::pdf::annotations::{
        decode_pdf_text_string, nearest_underline_color, pdf_rect_to_norm_rect,
        quad_points_to_rects,
    };
    use copinote::pdf::{ExtractedPdfAnnotation, LineBox, OutlineEntry, PageBBoxes, PdfResult, WordBox};

    // Bottom-left PDF coordinates flip cleanly to top-left normalized [0, 1].
    let page_box = (0.0, 0.0, 500.0, 1000.0);
    let rects = quad_points_to_rects(
        &[
            50.0, 800.0, 250.0, 800.0, 50.0, 780.0, 250.0, 780.0,
            50.0, 760.0, 150.0, 760.0, 50.0, 740.0, 150.0, 740.0,
        ],
        page_box,
    );
    assert_eq!(rects.len(), 2);
    assert!((rects[0].x0 - 0.1).abs() < 1e-6);
    assert!((rects[0].x1 - 0.5).abs() < 1e-6);
    assert!((rects[0].y0 - 0.2).abs() < 1e-6);
    assert!((rects[0].y1 - 0.22).abs() < 1e-6);
    assert!((rects[1].y0 - 0.24).abs() < 1e-6);
    assert!((rects[1].y1 - 0.26).abs() < 1e-6);

    let fallback = pdf_rect_to_norm_rect(&[100.0, 100.0, 400.0, 150.0], page_box).unwrap();
    assert!((fallback.x0 - 0.2).abs() < 1e-6);
    assert!((fallback.y0 - 0.85).abs() < 1e-6);
    assert!((fallback.y1 - 0.90).abs() < 1e-6);

    assert_eq!(nearest_underline_color(&[1.0, 1.0, 0.0]), "yellow");
    assert_eq!(nearest_underline_color(&[0.0, 0.9, 0.1]), "green");
    assert_eq!(nearest_underline_color(&[1.0, 0.1, 0.1]), "red");

    let utf16_be = [0xFE, 0xFF, 0x00, b'H', 0x00, b'i', 0x20, 0x19, 0x00, b's'];
    assert_eq!(decode_pdf_text_string(&utf16_be), "Hi\u{2019}s");

    struct EmbeddedAnnotStub;
    impl PdfBackend for EmbeddedAnnotStub {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(4)
        }
        fn render_page(
            &self,
            _pdf_path: &Path,
            _page: usize,
            _dpi: u16,
            out_png: &Path,
        ) -> PdfResult<PathBuf> {
            if let Some(parent) = out_png.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 255])))
                .save(out_png)
                .unwrap();
            Ok(out_png.to_path_buf())
        }
        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(vec![PageBBoxes {
                page: 3,
                width_pt: 500.0,
                height_pt: 1000.0,
                lines: vec![LineBox {
                    rect: NormalizedRect::new(0.1, 0.3, 0.6, 0.33).unwrap(),
                    words: vec![
                        WordBox {
                            text: "BBox".to_owned(),
                            rect: NormalizedRect::new(0.1, 0.3, 0.25, 0.33).unwrap(),
                        },
                        WordBox {
                            text: "Fallback".to_owned(),
                            rect: NormalizedRect::new(0.3, 0.3, 0.55, 0.33).unwrap(),
                        },
                    ],
                }],
            }])
        }
        fn extract_outline(&self, _pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
            Ok(vec![
                OutlineEntry {
                    title: "1: First".to_owned(),
                    page: 1,
                    children: Vec::new(),
                },
                OutlineEntry {
                    title: "2: Second".to_owned(),
                    page: 3,
                    children: Vec::new(),
                },
            ])
        }
        fn extract_annotations(&self, _pdf_path: &Path) -> PdfResult<Vec<ExtractedPdfAnnotation>> {
            Ok(vec![
                ExtractedPdfAnnotation {
                    page: 1,
                    subtype: "Highlight".to_owned(),
                    rects: vec![NormalizedRect::new(0.1, 0.2, 0.8, 0.23).unwrap()],
                    quote: "Pre-existing highlight".to_owned(),
                    color: "yellow".to_owned(),
                },
                ExtractedPdfAnnotation {
                    page: 3,
                    subtype: "Underline".to_owned(),
                    rects: vec![NormalizedRect::new(0.09, 0.29, 0.57, 0.34).unwrap()],
                    quote: String::new(), // triggers bbox fallback
                    color: "green".to_owned(),
                },
            ])
        }
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("book.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Study", "").unwrap();
    let dom = repo.create_dom_from_pdf("study", "Book", &pdf_path, 4).unwrap();

    let mut app = App::with_pdf_backend(repo, Arc::new(EmbeddedAnnotStub)).unwrap();
    app.open_dom_pdf("study", &dom.slug);

    let anns = app.repo().load_annotations("study", &dom.slug).unwrap();
    assert_eq!(anns.underlines.len(), 2);
    assert_eq!(anns.underlines[0].quote, "Pre-existing highlight");
    assert_eq!(anns.underlines[0].chapter.as_deref(), Some("chapters/1-first.md"));
    assert_eq!(anns.underlines[1].quote, "BBox Fallback");
    assert_eq!(anns.underlines[1].color, "green");
    assert_eq!(anns.underlines[1].chapter.as_deref(), Some("chapters/2-second.md"));

    let ch1 = app
        .repo()
        .load_chapter("study", &dom.slug, "chapters/1-first.md")
        .unwrap();
    assert!(ch1.contains("Pre-existing highlight"));
    let ch2 = app
        .repo()
        .load_chapter("study", &dom.slug, "chapters/2-second.md")
        .unwrap();
    assert!(ch2.contains("BBox Fallback"));

    // Re-opening is idempotent (no duplicate annotations).
    app.open_dom_pdf("study", &dom.slug);
    assert_eq!(
        app.repo().load_annotations("study", &dom.slug).unwrap().underlines.len(),
        2
    );
}

#[test]
fn refresh_command_syncs_external_source_pdf_and_imports_annotations() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use copinote::pdf::cache::{outline_json_path, page_png_path};
    use copinote::pdf::{ExtractedPdfAnnotation, OutlineEntry, PageBBoxes, PdfResult};

    struct DynamicAnnotStub {
        external_added: Arc<AtomicBool>,
    }

    impl PdfBackend for DynamicAnnotStub {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(3)
        }
        fn render_page(
            &self,
            _pdf_path: &Path,
            _page: usize,
            _dpi: u16,
            out_png: &Path,
        ) -> PdfResult<PathBuf> {
            if let Some(parent) = out_png.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 255])))
                .save(out_png)
                .unwrap();
            Ok(out_png.to_path_buf())
        }
        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }
        fn extract_outline(&self, _pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
            Ok(vec![OutlineEntry {
                title: "1: Intro".to_owned(),
                page: 1,
                children: Vec::new(),
            }])
        }
        fn extract_annotations(&self, _pdf_path: &Path) -> PdfResult<Vec<ExtractedPdfAnnotation>> {
            if self.external_added.load(Ordering::SeqCst) {
                Ok(vec![ExtractedPdfAnnotation {
                    page: 2,
                    subtype: "Highlight".to_owned(),
                    rects: vec![NormalizedRect::new(0.1, 0.4, 0.7, 0.44).unwrap()],
                    quote: "Externally highlighted sentence".to_owned(),
                    color: "yellow".to_owned(),
                }])
            } else {
                Ok(Vec::new())
            }
        }
    }

    let dir = TempDir::new().unwrap();
    let src_pdf = dir.path().join("external.pdf");
    fs::write(&src_pdf, b"%PDF-1.4 v1").unwrap();

    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Notes", "").unwrap();
    let external_added = Arc::new(AtomicBool::new(false));
    let mut app = App::with_pdf_backend(
        repo,
        Arc::new(DynamicAnnotStub {
            external_added: Arc::clone(&external_added),
        }),
    )
    .unwrap();
    app.select_project("notes");
    app.open_pdf_path(src_pdf.to_str().unwrap());

    let dom_v1 = app.repo().load_dom("notes", "external").unwrap();
    let cache_dir = app.repo().dom_cache_dir("notes", "external");
    let stale_png = page_png_path(&cache_dir, 2, 200);
    fs::write(&stale_png, b"stale").unwrap();
    assert!(outline_json_path(&cache_dir).exists());
    assert!(app.repo().load_annotations("notes", "external").unwrap().underlines.is_empty());

    // Simulate external PDF viewer saving a highlight to `source_path`.
    fs::write(&src_pdf, b"%PDF-1.4 v2 with highlight").unwrap();
    external_added.store(true, Ordering::SeqCst);

    execute_raw(&mut app, "/refresh");
    let dom_v2 = app.repo().load_dom("notes", "external").unwrap();
    assert_ne!(dom_v2.pdf_sha256, dom_v1.pdf_sha256);
    assert!(!stale_png.exists(), "stale cached PNG for page 2 should be cleared");
    assert!(outline_json_path(&cache_dir).exists(), "outline cache should be preserved");

    let anns = app.repo().load_annotations("notes", "external").unwrap();
    assert_eq!(anns.pdf_sha256, dom_v2.pdf_sha256);
    assert_eq!(anns.underlines.len(), 1);
    assert_eq!(anns.underlines[0].quote, "Externally highlighted sentence");
    assert_eq!(anns.underlines[0].chapter.as_deref(), Some("chapters/1-intro.md"));

    let ch_md = app
        .repo()
        .load_chapter("notes", "external", "chapters/1-intro.md")
        .unwrap();
    assert!(ch_md.contains("Externally highlighted sentence"));

    // Running /refresh again is idempotent (no duplicate imports).
    execute_raw(&mut app, "/refresh");
    assert_eq!(
        app.repo().load_annotations("notes", "external").unwrap().underlines.len(),
        1
    );
    assert!(app.status.as_ref().unwrap().text.contains("No new external annotations"));

    // Removing source_path degrades gracefully.
    fs::remove_file(&src_pdf).unwrap();
    execute_raw(&mut app, "/refresh");
    assert!(app.status.as_ref().unwrap().text.contains("Source file missing"));
}

#[test]
fn advanced_annotations_rotate_squiggly_line_ink_baseline_and_diagnostics() {
    use copinote::app::extract_text_for_rects;
    use copinote::pdf::annotations::{
        extract_pdf_annotations_report, ink_stroke_to_underline_rect,
        line_endpoints_to_underline_rect, pdf_point_to_norm,
    };
    use copinote::pdf::{LineBox, PageBBoxes, WordBox};
    use lopdf::{Document, Object, StringFormat, dictionary};

    // 1) Page /Rotate coordinate mapping.
    let pbox = (0.0, 0.0, 500.0, 1000.0);
    let (x0, y0) = pdf_point_to_norm(0.0, 1000.0, pbox, 0).unwrap();
    assert!((x0 - 0.0).abs() < 1e-6 && (y0 - 0.0).abs() < 1e-6);
    let (x90, y90) = pdf_point_to_norm(0.0, 1000.0, pbox, 90).unwrap();
    assert!((x90 - 1.0).abs() < 1e-6 && (y90 - 0.0).abs() < 1e-6);
    let (x180, y180) = pdf_point_to_norm(0.0, 1000.0, pbox, 180).unwrap();
    assert!((x180 - 1.0).abs() < 1e-6 && (y180 - 1.0).abs() < 1e-6);
    let (x270, y270) = pdf_point_to_norm(0.0, 1000.0, pbox, 270).unwrap();
    assert!((x270 - 0.0).abs() < 1e-6 && (y270 - 1.0).abs() < 1e-6);

    // 2) Heuristic /Line and /Ink acceptance & rejection.
    assert!(line_endpoints_to_underline_rect(&[50.0, 500.0, 250.0, 502.0], pbox, 0).is_some());
    assert!(line_endpoints_to_underline_rect(&[50.0, 100.0, 50.0, 500.0], pbox, 0).is_none()); // vertical
    assert!(line_endpoints_to_underline_rect(&[50.0, 500.0, 54.0, 500.0], pbox, 0).is_none()); // too short

    assert!(
        ink_stroke_to_underline_rect(&[50.0, 500.0, 120.0, 498.0, 200.0, 501.0], pbox, 0)
            .is_some()
    );
    assert!(
        ink_stroke_to_underline_rect(&[50.0, 200.0, 52.0, 350.0, 51.0, 500.0], pbox, 0)
            .is_none()
    );

    // 3) Thin baseline stroke picks the text line sitting right ABOVE the stroke.
    let page_bboxes = PageBBoxes {
        page: 1,
        width_pt: 500.0,
        height_pt: 1000.0,
        lines: vec![
            LineBox {
                rect: NormalizedRect::new(0.1, 0.20, 0.6, 0.22).unwrap(),
                words: vec![WordBox {
                    text: "Quantum".to_owned(),
                    rect: NormalizedRect::new(0.1, 0.20, 0.3, 0.22).unwrap(),
                }],
            },
            LineBox {
                rect: NormalizedRect::new(0.1, 0.25, 0.6, 0.27).unwrap(),
                words: vec![WordBox {
                    text: "Below".to_owned(),
                    rect: NormalizedRect::new(0.1, 0.25, 0.3, 0.27).unwrap(),
                }],
            },
        ],
    };
    let thin_stroke = [NormalizedRect::new(0.08, 0.222, 0.35, 0.226).unwrap()];
    assert_eq!(extract_text_for_rects(&page_bboxes, &thin_stroke, "Ink"), "Quantum");

    // 4) Real PDF with indirect /Subtype /Squiggly, horizontal /Line, horizontal /Ink, vertical /Ink, and /FreeText.
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let squiggly_subtype_id = doc.add_object(Object::Name(b"Squiggly".to_vec()));
    let a_squiggly = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => squiggly_subtype_id,
        "Rect" => vec![50.into(), 800.into(), 200.into(), 820.into()],
        "Contents" => Object::String(b"Entangled state".to_vec(), StringFormat::Literal),
        "C" => vec![1.0.into(), 0.2.into(), 0.2.into()],
    });
    let a_line_h = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Line",
        "L" => vec![50.into(), 700.into(), 250.into(), 700.into()],
        "Rect" => vec![50.into(), 698.into(), 250.into(), 702.into()],
    });
    let a_ink_h = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Ink",
        "InkList" => vec![Object::Array(vec![
            50.into(), 600.into(), 140.into(), 598.into(), 240.into(), 602.into(),
        ])],
        "Rect" => vec![50.into(), 598.into(), 240.into(), 602.into()],
    });
    let a_ink_v = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Ink",
        "InkList" => vec![Object::Array(vec![
            40.into(), 100.into(), 40.into(), 300.into(),
        ])],
        "Rect" => vec![39.into(), 100.into(), 41.into(), 300.into()],
    });
    let a_freetext = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "FreeText",
        "Rect" => vec![50.into(), 500.into(), 150.into(), 520.into()],
        "Contents" => Object::String(b"Margin note".to_vec(), StringFormat::Literal),
    });
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 500.into(), 1000.into()],
        "Annots" => vec![
            a_squiggly.into(),
            a_line_h.into(),
            a_ink_h.into(),
            a_ink_v.into(),
            a_freetext.into(),
        ],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("quantum.pdf");
    doc.save(&pdf_path).unwrap();

    let report = extract_pdf_annotations_report(&pdf_path).unwrap();
    assert!(report.warning.is_none());
    assert_eq!(report.annotations.len(), 4);
    assert_eq!(report.annotations[0].subtype, "Squiggly");
    assert_eq!(report.annotations[0].quote, "Entangled state");
    assert_eq!(report.annotations[0].color, "red");
    assert_eq!(report.annotations[1].subtype, "Line");
    assert_eq!(report.annotations[2].subtype, "Ink");
    assert_eq!(report.annotations[3].subtype, "FreeText");
    assert_eq!(report.annotations[3].quote, "Margin note");
    assert_eq!(report.unhandled_subtypes.get("Ink"), Some(&1)); // rejected vertical stroke
    assert_eq!(report.unhandled_subtypes.get("FreeText"), None);

    // 5) Non-PDF / corrupt stub surfaces a clear non-fatal warning.
    let bad_path = dir.path().join("bad.pdf");
    fs::write(&bad_path, b"not a pdf").unwrap();
    let bad_report = extract_pdf_annotations_report(&bad_path).unwrap();
    assert!(bad_report.annotations.is_empty());
    assert!(bad_report.warning.is_some());
}

#[test]
fn extracts_strikeout_and_text_notes_skipping_empty_notes() {
    use copinote::pdf::annotations::extract_pdf_annotations_report;
    use lopdf::{Document, Object, StringFormat, dictionary};

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    let a_strikeout = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "StrikeOut",
        "Rect" => vec![50.into(), 700.into(), 200.into(), 720.into()],
        "Contents" => Object::String(b"Obsolete claim".to_vec(), StringFormat::Literal),
    });
    let a_text_with_body = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![50.into(), 600.into(), 74.into(), 624.into()],
        "Contents" => Object::String(b"Check equation 3".to_vec(), StringFormat::Literal),
    });
    let a_text_empty = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![80.into(), 600.into(), 104.into(), 624.into()],
    });

    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 500.into(), 1000.into()],
        "Annots" => vec![a_strikeout.into(), a_text_with_body.into(), a_text_empty.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("notes.pdf");
    doc.save(&pdf_path).unwrap();

    let report = extract_pdf_annotations_report(&pdf_path).unwrap();
    assert!(report.warning.is_none());
    assert_eq!(report.annotations.len(), 2);
    assert_eq!(report.annotations[0].subtype, "StrikeOut");
    assert_eq!(report.annotations[0].quote, "Obsolete claim");
    assert_eq!(report.annotations[1].subtype, "Text");
    assert_eq!(report.annotations[1].quote, "Check equation 3");
}

#[test]
fn backward_page_jump_lands_at_end_and_heals_corrupt_cached_png() {
    use std::path::PathBuf;
    use std::sync::Arc;
    use copinote::pdf::cache::page_png_path;
    use copinote::pdf::{PageBBoxes, PdfResult};

    struct TallPageStub;
    impl PdfBackend for TallPageStub {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(3)
        }
        fn render_page(
            &self,
            _pdf_path: &Path,
            _page: usize,
            _dpi: u16,
            out_png: &Path,
        ) -> PdfResult<PathBuf> {
            if let Some(parent) = out_png.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            // Write tall image to a unique temp path so Fit-Width viewport has non-zero `max_scroll_px`.
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = out_png.with_extension(format!("tmp-{id}.png"));
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(100, 400, Rgba([255, 255, 255, 255])))
                .save(&tmp)
                .unwrap();
            fs::rename(&tmp, out_png).unwrap();
            Ok(out_png.to_path_buf())
        }
        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }
    }

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("long.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Read", "").unwrap();
    let dom = repo.create_dom_from_pdf("read", "Long", &pdf_path, 3).unwrap();

    let mut app = App::with_pdf_backend(repo, Arc::new(TallPageStub)).unwrap();
    app.open_dom_pdf("read", &dom.slug);
    app.update_pdf_viewport_protocol(40, 10);
    assert!(app.pdf_viewer.as_ref().unwrap().max_scroll_px > 0);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().scroll_px, 0);

    // Pressing k on page 1 stays at top (0).
    app.handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().scroll_px, 0);

    // Jump to page 2 (direct jump lands at top).
    app.pdf_goto_page(2);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().scroll_px, 0);

    // `k` from top of page 2 jumps to bottom of page 1.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);
    app.update_pdf_viewport_protocol(40, 10);
    let viewer = app.pdf_viewer.as_ref().unwrap();
    assert_eq!(viewer.scroll_px, viewer.max_scroll_px);
    assert!(viewer.scroll_px > 0);

    // `Up` arrow from page 3 also lands at bottom of page 2.
    app.pdf_goto_page(3);
    app.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    app.update_pdf_viewport_protocol(40, 10);
    let viewer = app.pdf_viewer.as_ref().unwrap();
    assert_eq!(viewer.scroll_px, viewer.max_scroll_px);

    // Corrupt cached PNG on page 1 is automatically removed, re-rendered, and decoded cleanly.
    let cache_dir = app.repo().dom_cache_dir("read", &dom.slug);
    let p1_png = page_png_path(&cache_dir, 1, 200);
    fs::write(&p1_png, b"truncated png garbage").unwrap();
    app.pdf_goto_page(1);
    let viewer = app.pdf_viewer.as_ref().unwrap();
    assert!(viewer.last_error.is_none());
    assert!(viewer.composited_image.is_some());
}

#[test]
fn strips_legacy_page_link_lines_from_existing_chapters_on_refresh() {
    use copinote::domain::strip_legacy_underline_link_lines;

    let legacy = "---\npage: 1\n---\n\n# Intro\n\n> Quoted line\n> — [p.1](copinote://ul/ul_1)\n\n> Second quote\n> - [p.2](copinote://ul/ul_2)\n";
    let (cleaned, removed) = strip_legacy_underline_link_lines(legacy);
    assert_eq!(removed, 2);
    assert_eq!(
        cleaned,
        "---\npage: 1\n---\n\n# Intro\n\n> Quoted line\n\n> Second quote\n"
    );

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("book.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    repo.create_project("Study", "").unwrap();
    let dom = repo.create_dom_from_pdf("study", "Book", &pdf_path, 2).unwrap();
    let ch = repo.create_chapter("study", &dom.slug, "Intro").unwrap();
    repo.save_chapter("study", &dom.slug, &ch.rel_path, legacy).unwrap();

    let app = App::new(repo).unwrap();
    app.import_embedded_pdf_annotations("study", &dom.slug);
    let after = app.repo().load_chapter("study", &dom.slug, &ch.rel_path).unwrap();
    assert!(!after.contains("copinote://ul/"));
    assert!(!after.contains("[p.1]"));
    assert!(!after.contains("[p.2]"));
    assert!(after.contains("> Quoted line"));
    assert!(after.contains("> Second quote"));
}

#[test]
fn png_cache_eviction_and_clear_all_preserve_metadata_and_protected_page() {
    use copinote::pdf::cache::{clear_all_rendered_page_pngs, evict_png_cache_to_limit};

    let tmp = tempfile::tempdir().unwrap();
    let projects_dir = tmp.path().join("projects");
    let dom1 = projects_dir.join("proj-a").join("doms").join("doc-1");
    let cache1 = dom1.join(".cache");
    let bboxes1 = cache1.join("bboxes");
    fs::create_dir_all(&bboxes1).unwrap();

    let p1 = cache1.join("page-1-200.png");
    let p2 = cache1.join("page-2-200.png");
    let p3 = cache1.join("page-3-200.png");
    let outline = cache1.join("outline.json");
    let bbox = bboxes1.join("page-1.json");
    let pdf = dom1.join("document.pdf");
    let ann = dom1.join("annotations.json");

    fs::write(&p1, vec![1u8; 1024]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&p2, vec![2u8; 1024]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&p3, vec![3u8; 1024]).unwrap();
    fs::write(&outline, "[]").unwrap();
    fs::write(&bbox, "{}").unwrap();
    fs::write(&pdf, b"%PDF-1.4").unwrap();
    fs::write(&ann, "{}").unwrap();

    // Limit to 2200 bytes, protecting p1 (oldest): 3072 -> 2048 evicts only p2, keeps p1 & p3.
    let reclaimed = evict_png_cache_to_limit(&cache1, 2200, Some(&p1));
    assert_eq!(reclaimed, 1024);
    assert!(p1.exists(), "protected page must stay");
    assert!(!p2.exists(), "oldest unprotected page must be evicted");
    assert!(p3.exists(), "newest page should remain when under cap after eviction");
    assert!(outline.exists());
    assert!(bbox.exists());

    // Add a second DOM cache and verify clear_all_rendered_page_pngs cleans both safely.
    let cache2 = projects_dir
        .join("proj-b")
        .join("doms")
        .join("doc-2")
        .join(".cache");
    fs::create_dir_all(&cache2).unwrap();
    let p4 = cache2.join("page-1-200.png");
    fs::write(&p4, vec![4u8; 2048]).unwrap();

    let (removed, bytes) = clear_all_rendered_page_pngs(&projects_dir);
    assert_eq!(removed, 3);
    assert_eq!(bytes, 4096);
    assert!(!p1.exists());
    assert!(!p3.exists());
    assert!(!p4.exists());
    assert!(outline.exists());
    assert!(bbox.exists());
    assert!(pdf.exists());
    assert!(ann.exists());
}

#[test]
fn nested_chapters_keep_preorder_in_dom_toml_and_floating_browser_with_folder_icons() {
    use std::path::PathBuf;
    use std::sync::Arc;
    use copinote::pdf::cache::outline_json_path;
    use copinote::pdf::{OutlineEntry, PageBBoxes, PdfResult};

    struct EmptyStub;
    impl PdfBackend for EmptyStub {
        fn page_count(&self, _: &Path) -> PdfResult<usize> {
            Ok(20)
        }
        fn render_page(&self, _: &Path, _: usize, _: u16, out: &Path) -> PdfResult<PathBuf> {
            Ok(out.to_path_buf())
        }
        fn extract_bboxes(&self, _: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::init(Config::for_repo_root(tmp.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = tmp.path().join("quantum.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let mut dom = repo
        .create_dom_from_pdf("books", "Quantum", &pdf_path, 20)
        .unwrap();

    // Seed an outline with nested subsections (depth 3).
    let outline = vec![
        OutlineEntry {
            title: "Chapter 1".to_owned(),
            page: 1,
            children: vec![OutlineEntry {
                title: "States".to_owned(),
                page: 3,
                children: vec![OutlineEntry {
                    title: "Qubits".to_owned(),
                    page: 4,
                    children: Vec::new(),
                }],
            }],
        },
        OutlineEntry {
            title: "Chapter 2".to_owned(),
            page: 10,
            children: Vec::new(),
        },
    ];
    let cache_dir = repo.dom_cache_dir("books", &dom.slug);
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(
        outline_json_path(&cache_dir),
        serde_json::to_string(&outline).unwrap(),
    )
    .unwrap();

    // Simulate legacy DOM that already had only top-level chapters.
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/chapter-1.md", "Chapter 1", 1, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/chapter-2.md", "Chapter 2", 10, &[])
        .unwrap();
    dom = repo.load_dom("books", &dom.slug).unwrap();
    assert_eq!(dom.chapters.len(), 2);

    let mut app = App::with_pdf_backend(repo.clone(), Arc::new(EmptyStub)).unwrap();
    let created = app.auto_parse_pdf_chapters("books", &dom.slug);
    assert_eq!(created, 2);

    // dom.toml must now be in parent->child pre-order (not appended at the end).
    let updated = repo.load_dom("books", &dom.slug).unwrap();
    assert_eq!(
        updated.chapters,
        vec![
            "chapters/chapter-1.md",
            "chapters/chapter-1/states.md",
            "chapters/chapter-1/states/qubits.md",
            "chapters/chapter-2.md",
        ]
    );

    // Focus Mode `ff` floating Browser must preserve tree pre-order, depths, and expandable flags.
    app.open_chapter_in_pdf("books", &dom.slug, "chapters/chapter-1.md", "chapter-1.md");
    let (_, floating) = app.floating_pdf_chapter_nodes();
    let summary: Vec<(&str, usize, bool)> = floating
        .iter()
        .map(|n| (n.entity.display_name(), n.depth, n.expandable))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("chapter-1", 0, true),
            ("states", 1, true),
            ("qubits", 2, false),
            ("chapter-2", 0, false),
        ]
    );

    // Also add a leaf section under Chapter 1 to verify both section icons.
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/chapter-1/summary.md", "Summary", 8, &[])
        .unwrap();

    let render_text = |app: &App| -> String {
        let backend = ratatui::backend::TestBackend::new(80, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| copinote::ui::browser::render(f, f.area(), app))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    };

    // Closed PDF uses U+F02D.
    app.expand_project("books");
    app.expanded_doms.remove(&("books".to_owned(), dom.slug.clone()));
    app.reload_tree().unwrap();
    let pdf_closed = render_text(&app);
    assert!(pdf_closed.contains('\u{f02d}'), "expected closed PDF icon U+F02D");

    // Open PDF uses U+EDE2; top-level chapter uses U+F069F; section with children U+F02E;
    // section without children U+F097; sub-section U+F060D.
    app.expand_dom("books", &dom.slug);
    app.reload_tree().unwrap();
    app.select_chapter("books", &dom.slug, "chapters/chapter-1/states/qubits.md");
    app.reload_tree().unwrap();
    let expanded = render_text(&app);
    assert!(expanded.contains('\u{ede2}'), "expected open PDF icon U+EDE2");
    assert!(expanded.contains('\u{f069f}'), "expected chapter icon U+F069F");
    assert!(expanded.contains('\u{f02e}'), "expected section-with-children icon U+F02E");
    assert!(expanded.contains('\u{f097}'), "expected leaf section icon U+F097");
    assert!(expanded.contains('\u{f060d}'), "expected sub-section icon U+F060D");
}

#[test]
fn save_points_stay_within_part_page_range_and_self_heal_out_of_bounds() {
    use copinote::domain::ChapterSavePoint;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;
    use std::sync::Arc;
    use copinote::pdf::{PageBBoxes, PdfResult};

    struct Stub20;
    impl PdfBackend for Stub20 {
        fn page_count(&self, _: &Path) -> PdfResult<usize> {
            Ok(20)
        }
        fn render_page(&self, _: &Path, _: usize, _: u16, out: &Path) -> PdfResult<PathBuf> {
            Ok(out.to_path_buf())
        }
        fn extract_bboxes(&self, _: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(Vec::new())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::init(Config::for_repo_root(tmp.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = tmp.path().join("quantum.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("books", "Quantum", &pdf_path, 20)
        .unwrap();

    // Chapter 1 (p.2..=11) with sections:
    //   sec-a (p.3..=5), sub-a1 (p.4..=4), sec-b (p.6..=6), sec-c (p.6..=11)
    // Chapter 2 (p.12..=20)
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch1.md", "Ch1", 2, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch1/sec-a.md", "Sec A", 3, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch1/sec-a/sub-a1.md", "Sub A1", 4, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch1/sec-b.md", "Sec B", 6, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch1/sec-c.md", "Sec C", 6, &[])
        .unwrap();
    repo.create_structured_chapter_at_rel("books", &dom.slug, "chapters/ch2.md", "Ch2", 12, &[])
        .unwrap();

    let mut app = App::with_pdf_backend(repo.clone(), Arc::new(Stub20)).unwrap();

    // 1) Verify computed page ranges across parent, section, sub-section, same-page sibling, and last chapter.
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch1.md"), Some((2, 11)));
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch1/sec-a.md"), Some((3, 5)));
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch1/sec-a/sub-a1.md"), Some((4, 5)));
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch1/sec-b.md"), Some((6, 6)));
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch1/sec-c.md"), Some((6, 11)));
    assert_eq!(app.chapter_page_range("books", &dom.slug, "chapters/ch2.md"), Some((12, 20)));

    // 2) Open sec-a (p.3..=5), scroll 3 -> 5 -> 6 (crossing into sec-b) -> exit Focus Mode.
    //    Save point for sec-a must stay at 5 (last in-range page), NEVER 6!
    app.open_chapter_in_pdf("books", &dom.slug, "chapters/ch1/sec-a.md", "Sec A");
    app.pdf_goto_page(5);
    app.pdf_goto_page(6); // crosses out of sec-a
    app.pdf_goto_page(15); // way into ch2
    app.close_right_panel();
    let d1 = repo.load_dom("books", &dom.slug).unwrap();
    assert_eq!(
        d1.save_point("chapters/ch1/sec-a.md").map(|s| s.page),
        Some(5),
        "save point must record last in-range page and not cross into another part"
    );

    // 3) Scrolling backward before a part's start_page must not overwrite its save point either.
    app.open_chapter_in_pdf("books", &dom.slug, "chapters/ch2.md", "Ch2");
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 12);
    app.pdf_goto_page(14);
    app.pdf_goto_page(11); // crosses backward into ch1
    app.close_right_panel();
    let d2 = repo.load_dom("books", &dom.slug).unwrap();
    assert_eq!(d2.save_point("chapters/ch2.md").map(|s| s.page), Some(14));

    // 4) Switching ONLY the left Live Note (`ff` from LiveNote) to ch2 while PDF sits on p.3 (sec-a)
    //    must NOT corrupt ch2's save point with p.3!
    app.open_chapter_details("books", &dom.slug, "chapters/ch1/sec-a.md", "Sec A");
    app.pdf_goto_page(3);
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for c in "ch2".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.live_note.as_ref().map(|n| n.rel_path.as_str()),
        Some("chapters/ch2.md")
    );
    app.close_right_panel();
    let d3 = repo.load_dom("books", &dom.slug).unwrap();
    assert_eq!(d3.save_point("chapters/ch2.md").map(|s| s.page), Some(14));

    // 5) Pre-existing out-of-bounds save point in dom.toml self-heals to start_page on open.
    let mut corrupted = repo.load_dom("books", &dom.slug).unwrap();
    corrupted.set_save_point(
        "chapters/ch1/sec-b.md",
        ChapterSavePoint {
            page: 18, // out of range for sec-b (6..=6)
            scroll_px: 400,
            text_scroll: 10,
            note_row: 0,
        },
    );
    repo.update_dom("books", &dom.slug, corrupted).unwrap();
    app.open_chapter_in_pdf("books", &dom.slug, "chapters/ch1/sec-b.md", "Sec B");
    let viewer = app.pdf_viewer.as_ref().unwrap();
    assert_eq!(viewer.current_page, 6);
    assert_eq!(viewer.scroll_px, 0);
}
