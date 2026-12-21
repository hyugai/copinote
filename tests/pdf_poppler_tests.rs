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
    assert!(viewer.protocol.is_some() || viewer.composited_image.is_some());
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
    assert!(screen_sx.contains("Proto: Sixel 8x16 raw"));
    assert!(screen_sx.contains("Fit-Width 100%"));
    assert!(screen_sx.contains("Up/Dn:pg z:full +/-"));

    // w/b in read-only Sixel mode leaves current_bboxes unloaded and word_idx unchanged.
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    assert!(app_sx.pdf_viewer.as_ref().unwrap().current_bboxes.is_none());
    assert_eq!(app_sx.pdf_viewer.as_ref().unwrap().annotate.word_idx, 0);

    // z toggles fullscreen PDF mode (expands across full terminal width).
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
    assert!(app_sx.pdf_fullscreen);
    terminal.draw(|frame| ui::render(frame, &mut app_sx)).unwrap();
    let full_first: String = (0..110)
        .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
        .collect();
    assert_eq!(full_first.chars().next(), Some('┌'));
    assert_eq!(full_first.chars().nth(109), Some('┐'));
    assert!(!full_first.contains("Browser"));
    app_sx.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
    assert!(!app_sx.pdf_fullscreen);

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
    assert!(saved_md.contains("page: 2"));
    assert!(saved_md.contains("## Sub A"));

    let mut app = App::new(repo).unwrap();
    app.expand_dom("study", &dom.slug);
    app.reload_tree().unwrap();
    app.select_chapter("study", &dom.slug, &ch.rel_path);
    assert_eq!(app.right_panel, RightPanelView::Hidden);

    // Enter on chapter opens the PDF and jumps straight to page 2.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert_eq!(app.focus, Focus::RightPanel);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
}
