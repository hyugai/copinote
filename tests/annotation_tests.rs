use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use copinote::app::{App, Focus, Mode, RightPanelView};
use copinote::command::handlers::execute_raw;
use copinote::config::Config;
use copinote::domain::{NormalizedRect, extract_underline_links};
use copinote::editor::{PdfAnnotateState, RightEditor};
use copinote::pdf::{LineBox, PageBBoxes, PdfBackend, PdfResult, WordBox};
use copinote::storage::Repository;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, Rgba, RgbaImage};
use tempfile::TempDir;

struct MockPdfBackend {
    pages: Vec<PageBBoxes>,
}

impl PdfBackend for MockPdfBackend {
    fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
        Ok(self.pages.len())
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
            200,
            200,
            Rgba([255, 255, 255, 255]),
        ));
        img.save(out_png).unwrap();
        Ok(out_png.to_path_buf())
    }

    fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
        Ok(self.pages.clone())
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn sample_page(page: usize) -> PageBBoxes {
    PageBBoxes {
        page,
        width_pt: 600.0,
        height_pt: 800.0,
        lines: vec![
            LineBox {
                rect: NormalizedRect::new(0.1, 0.1, 0.8, 0.13).unwrap(),
                words: vec![
                    WordBox {
                        text: "Consensus".into(),
                        rect: NormalizedRect::new(0.1, 0.1, 0.3, 0.13).unwrap(),
                    },
                    WordBox {
                        text: "requires".into(),
                        rect: NormalizedRect::new(0.32, 0.1, 0.55, 0.13).unwrap(),
                    },
                ],
            },
            LineBox {
                rect: NormalizedRect::new(0.1, 0.15, 0.8, 0.18).unwrap(),
                words: vec![
                    WordBox {
                        text: "leader".into(),
                        rect: NormalizedRect::new(0.1, 0.15, 0.28, 0.18).unwrap(),
                    },
                    WordBox {
                        text: "election.".into(),
                        rect: NormalizedRect::new(0.30, 0.15, 0.52, 0.18).unwrap(),
                    },
                ],
            },
        ],
    }
}

fn setup_mock_app() -> (TempDir, App) {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let backend = Arc::new(MockPdfBackend {
        pages: vec![sample_page(1), sample_page(2)],
    });
    let app = App::with_pdf_backend(repo, backend).unwrap();
    (dir, app)
}

#[test]
fn multiline_visual_selection_produces_one_rect_per_line() {
    let page = sample_page(1);
    let mut annotate = PdfAnnotateState::default();
    annotate.active = true;
    annotate.line_idx = 0;
    annotate.word_idx = 0;
    annotate.toggle_visual();
    annotate.move_line_down(&page, 1);
    annotate.move_word_right(&page);

    let (rects, quote) = annotate.selection_rects_and_quote(&page);
    assert_eq!(rects.len(), 2);
    assert_eq!(quote, "Consensus requires leader election.");
    assert!((rects[0].x0 - 0.1).abs() < 1e-6);
    assert!((rects[0].x1 - 0.55).abs() < 1e-6);
    assert!((rects[1].x0 - 0.1).abs() < 1e-6);
    assert!((rects[1].x1 - 0.52).abs() < 1e-6);
}

#[test]
fn universal_edit_project_dom_and_chapter_editors() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Systems");

    // 1) Edit Project: change description and tags, Esc to Browser, save with :w.
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.active_editor, Some(RightEditor::Project(_))));
    app.handle_key_event(key(KeyCode::Down)); // Description field.
    for ch in "Papers".chars() {
        app.handle_key_event(key(KeyCode::Char(ch)));
    }
    app.handle_key_event(key(KeyCode::Down)); // Tags field.
    for ch in "dist, raft".chars() {
        app.handle_key_event(key(KeyCode::Char(ch)));
    }
    assert!(app.is_dirty());
    app.handle_key_event(key(KeyCode::Esc));
    app.handle_key_event(key(KeyCode::Char(':')));
    app.handle_key_event(key(KeyCode::Char('w')));
    app.handle_key_event(key(KeyCode::Enter));
    assert!(!app.is_dirty());

    let proj = app.repo().load_project("systems").unwrap();
    assert_eq!(proj.description, "Papers");
    assert_eq!(proj.tags, vec!["dist", "raft"]);

    // Import PDF (auto-creates fallback `01-raft.md`) and add two chapters.
    let pdf_path = dir.path().join("raft.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/chapter Intro");
    execute_raw(&mut app, "/chapter Methods");

    // 2) Edit DOM directly (DOM wrapper is hidden in Browser tree): reorder chapters with Shift+J and save.
    let initial_dom = app.repo().load_dom("systems", "raft").unwrap();
    app.active_editor = Some(RightEditor::Dom(copinote::editor::DomEditor::new(
        "systems".to_owned(),
        initial_dom.slug.clone(),
        initial_dom.title.clone(),
        initial_dom.chapters.clone(),
    )));
    app.right_panel = RightPanelView::Edit;
    app.focus_right_panel();
    assert!(matches!(app.active_editor, Some(RightEditor::Dom(_))));
    app.handle_key_event(key(KeyCode::Tab)); // Switch to chapter list.
    app.handle_key_event(key(KeyCode::Char('J'))); // Swap 01-raft & 02-intro.
    app.handle_key_event(key(KeyCode::Char(':')));
    app.handle_key_event(key(KeyCode::Char('w')));
    app.handle_key_event(key(KeyCode::Enter));

    let dom = app.repo().load_dom("systems", "raft").unwrap();
    assert_eq!(
        dom.chapters,
        vec![
            "chapters/02-intro.md",
            "chapters/01-raft.md",
            "chapters/03-methods.md"
        ]
    );

    // 3) Edit Chapter: inline Vim editor (o + insert + Esc + :w; ':' in insert writes literal ':').
    app.focus = Focus::Browser;
    app.select_chapter("systems", "raft", "chapters/02-intro.md");
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.active_editor, Some(RightEditor::Chapter(_))));
    app.handle_key_event(key(KeyCode::Char('o')));
    for ch in "Hello note".chars() {
        app.handle_key_event(key(KeyCode::Char(ch)));
    }
    app.handle_key_event(key(KeyCode::Esc));
    assert!(app.is_dirty());
    // Ctrl-s no longer saves.
    app.handle_key_event(ctrl('s'));
    assert!(app.is_dirty());
    // :w saves.
    app.handle_key_event(key(KeyCode::Char(':')));
    app.handle_key_event(key(KeyCode::Char('w')));
    app.handle_key_event(key(KeyCode::Enter));
    assert!(!app.is_dirty());

    let saved_md = app
        .repo()
        .load_chapter("systems", "raft", "chapters/02-intro.md")
        .unwrap();
    assert!(saved_md.contains("Hello note"));
}

#[test]
fn pdf_annotate_underline_cite_two_way_jump_and_delete_strips_link() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Reading");
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/chapter Notes");

    // Select PDF node and enter /edit (PDF annotate mode).
    app.focus = Focus::Browser;
    app.select_pdf("reading", "paper");
    execute_raw(&mut app, "/edit");
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);

    // Move to page 2, select "Consensus requires", underline with 'u'.
    // `u` auto-appends into the owning chapter (`01-paper.md`, `page: 1`), and `c` deduplicates.
    app.handle_key_event(key(KeyCode::PageDown));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    app.handle_key_event(key(KeyCode::Char('v')));
    app.handle_key_event(key(KeyCode::Char('l')));
    app.handle_key_event(key(KeyCode::Char('u')));

    let anns = app.repo().load_annotations("reading", "paper").unwrap();
    assert_eq!(anns.underlines.len(), 1);
    let ul = &anns.underlines[0];
    assert_eq!(ul.page, 2);
    assert_eq!(ul.quote, "Consensus requires");
    assert_eq!(ul.chapter.as_deref(), Some("chapters/01-paper.md"));

    // Pressing `c` again does not duplicate the link.
    app.handle_key_event(key(KeyCode::Char('c')));

    let ch_md = app
        .repo()
        .load_chapter("reading", "paper", "chapters/01-paper.md")
        .unwrap();
    let links = extract_underline_links(&ch_md);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].underline_id, ul.id);

    // Reset to page 1, open chapter editor, jump back to underline via Enter!
    app.pdf_goto_page(1);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);
    app.focus = Focus::Browser;
    app.select_chapter("reading", "paper", "chapters/01-paper.md");
    execute_raw(&mut app, "/edit");
    app.handle_key_event(key(KeyCode::Char('G'))); // Last line has the link.
    app.handle_key_event(key(KeyCode::Enter));
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    assert_eq!(
        app.pdf_viewer
            .as_ref()
            .unwrap()
            .annotate
            .active_underline_id
            .as_deref(),
        Some(ul.id.as_str())
    );

    // Re-enter annotate mode and /del active underline -> warns about link & strips on 'y'.
    app.pdf_viewer.as_mut().unwrap().annotate.active = true;
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/del");
    assert_eq!(app.mode, Mode::ConfirmDelete);
    assert!(app
        .pending_delete
        .as_ref()
        .unwrap()
        .prompt
        .contains("1 chapter link(s)"));
    app.handle_key_event(key(KeyCode::Char('y')));

    assert!(app
        .repo()
        .load_annotations("reading", "paper")
        .unwrap()
        .underlines
        .is_empty());
    let updated_md = app
        .repo()
        .load_chapter("reading", "paper", "chapters/01-paper.md")
        .unwrap();
    assert!(extract_underline_links(&updated_md).is_empty());
}

#[test]
fn edit_on_closed_pdf_or_focused_pdf_viewer_enters_annotate_mode() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Docs");
    let pdf_path = dir.path().join("guide.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("docs", "Guide", &pdf_path, 2)
        .unwrap();
    app.repo()
        .create_chapter("docs", &dom.slug, "Intro")
        .unwrap();
    app.expand_dom("docs", &dom.slug);
    app.reload_tree().unwrap();

    // 1) `/edit` on a closed PDF row auto-opens the PDF and enters annotate mode.
    app.focus = Focus::Browser;
    app.select_pdf("docs", &dom.slug);
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert!(app.active_editor.is_none());
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert_eq!(app.focus, Focus::RightPanel);

    // Exit annotate mode (Esc keeps PDF viewer open in read-only mode).
    app.handle_key_event(key(KeyCode::Esc));
    assert!(!app.pdf_viewer.as_ref().unwrap().annotate.active);

    // 2) Select a Chapter `.md` row in Browser, focus open PDF viewer, run `/edit` ->
    //    must annotate the open PDF rather than opening the Chapter Markdown editor.
    app.select_chapter("docs", &dom.slug, "chapters/01-intro.md");
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert!(app.active_editor.is_none());
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);

    // 3) Focus Browser on Chapter `.md` row and run `/edit` -> opens Chapter Markdown editor.
    app.focus = Focus::Browser;
    app.select_chapter("docs", &dom.slug, "chapters/01-intro.md");
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.active_editor, Some(RightEditor::Chapter(_))));
}
