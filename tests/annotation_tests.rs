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

    // 1) /edit is restricted to notes and PDFs (rejects Project).
    execute_raw(&mut app, "/edit");
    assert!(app.active_editor.is_none());
    assert!(app
        .status
        .as_ref()
        .unwrap()
        .text
        .contains("effective for notes and PDFs"));

    // Create standalone & nested notes via /note, then queue external editor with `i`.
    execute_raw(&mut app, "/note Overview");
    execute_raw(&mut app, "/note Details");
    assert!(app.repo().note_path("systems", "notes/overview.md").exists());
    assert!(app
        .repo()
        .note_path("systems", "notes/overview/details.md")
        .exists());
    execute_raw(&mut app, "/edit");
    let req = app.pending_external_edit.take().expect("external edit for note");
    assert!(req.path.ends_with("notes/overview/details.md"));
    fs::write(&req.path, "# Details\nNested note body\n").unwrap();
    app.finish_external_edit(&req);
    assert!(app
        .repo()
        .load_note("systems", "notes/overview/details.md")
        .unwrap()
        .contains("Nested note body"));

    // Import PDF (auto-creates fallback `chapters/main.md`) and add two chapters.
    let pdf_path = dir.path().join("raft.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/chapter Intro");
    execute_raw(&mut app, "/chapter Methods");

    // 2) Edit Chapter note: queues external editor (`$EDITOR`).
    app.focus = Focus::Browser;
    app.select_chapter("systems", "raft", "chapters/intro.md");
    execute_raw(&mut app, "/edit");
    let req = app
        .pending_external_edit
        .take()
        .expect("external edit for chapter");
    assert!(req.path.ends_with("chapters/intro.md"));
    // Also verify built-in ChapterEditor Vim save semantics directly.
    let ch_content = app
        .repo()
        .load_chapter("systems", "raft", "chapters/intro.md")
        .unwrap();
    app.active_editor = Some(RightEditor::Chapter(copinote::editor::ChapterEditor::new(
        "systems".to_owned(),
        "raft".to_owned(),
        "chapters/intro.md".to_owned(),
        &ch_content,
    )));
    app.right_panel = RightPanelView::Edit;
    app.focus = Focus::RightPanel;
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
        .load_chapter("systems", "raft", "chapters/intro.md")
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

    // Annotate UI is minimal: no [CUR] or [VIS] footer line inside the PDF panel.
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 26)).unwrap();
    terminal
        .draw(|frame| copinote::ui::render(frame, &mut app))
        .unwrap();
    let cur_screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(!cur_screen.contains("[CUR]"));

    app.handle_key_event(key(KeyCode::Char('v')));
    terminal
        .draw(|frame| copinote::ui::render(frame, &mut app))
        .unwrap();
    let vis_screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(!vis_screen.contains("[VIS]"));

    app.handle_key_event(key(KeyCode::Char('l')));
    app.handle_key_event(key(KeyCode::Char('u')));

    // Underlines are staged in memory until `:w` (dirty `*` shown in viewer title).
    assert!(app.is_dirty());
    assert!(app.pdf_viewer.as_ref().unwrap().dirty);
    assert!(app
        .repo()
        .load_annotations("reading", "paper")
        .unwrap()
        .underlines
        .is_empty());

    // :w persists staged underlines and links the owning chapter (`c1.paper.md`).
    execute_raw(&mut app, ":w");
    assert!(!app.is_dirty());
    assert!(!app.pdf_viewer.as_ref().unwrap().dirty);

    let anns = app.repo().load_annotations("reading", "paper").unwrap();
    assert_eq!(anns.underlines.len(), 1);
    let ul = &anns.underlines[0];
    assert_eq!(ul.page, 2);
    assert_eq!(ul.quote, "Consensus requires");
    assert_eq!(ul.chapter.as_deref(), Some("chapters/main.md"));

    // Pressing `c` again does not duplicate the link.
    app.handle_key_event(key(KeyCode::Char('c')));

    let ch_md = app
        .repo()
        .load_chapter("reading", "paper", "chapters/main.md")
        .unwrap();
    assert!(ch_md.contains("> Consensus requires"));
    assert!(!ch_md.contains("copinote://ul/"));
    assert!(!ch_md.contains("[p.2]"));
    assert_eq!(ch_md.matches("> Consensus requires").count(), 1);
    assert!(extract_underline_links(&ch_md).is_empty());

    // Reset to page 1, open chapter editor, jump back to underline via Enter!
    app.pdf_goto_page(1);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 1);
    app.active_editor = Some(RightEditor::Chapter(copinote::editor::ChapterEditor::new(
        "reading".to_owned(),
        "paper".to_owned(),
        "chapters/main.md".to_owned(),
        &ch_md,
    )));
    app.right_panel = RightPanelView::Edit;
    app.focus = Focus::RightPanel;
    app.handle_key_event(key(KeyCode::Char('G'))); // Last line has the quote.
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

    // Re-enter annotate mode and /del active underline -> warns about link & strips quote on 'y'.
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
        .load_chapter("reading", "paper", "chapters/main.md")
        .unwrap();
    assert!(!updated_md.contains("> Consensus requires"));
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

    // Esc and Tab must NOT exit PDF annotate mode; only :q/:q!/:wq exit back to read-only.
    app.handle_key_event(key(KeyCode::Esc));
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    app.handle_key_event(key(KeyCode::Tab));
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert_eq!(app.focus, Focus::RightPanel);
    execute_raw(&mut app, ":q");
    assert!(!app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert!(app.has_open_pdf());

    // 2) Select a Chapter `.md` row in Browser, focus open PDF viewer, run `/edit` ->
    //    must annotate the open PDF rather than opening the Chapter Markdown editor.
    app.select_chapter("docs", &dom.slug, "chapters/intro.md");
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert!(app.active_editor.is_none());
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);

    // 3) Focus Browser on Chapter `.md` row and run `/edit` -> queues external editor.
    app.focus = Focus::Browser;
    app.select_chapter("docs", &dom.slug, "chapters/intro.md");
    execute_raw(&mut app, "/edit");
    let req = app
        .pending_external_edit
        .take()
        .expect("external edit for chapter");
    assert!(req.path.ends_with("chapters/intro.md"));
}

#[test]
fn chapter_editor_w_and_b_word_motions_wrap_and_support_counts() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Docs");
    let pdf_path = dir.path().join("guide.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/chapter Notes");

    let sample = "alpha beta: gamma\n\ndelta epsilon";
    app.repo()
        .save_chapter("docs", "guide", "chapters/notes.md", sample)
        .unwrap();
    app.active_editor = Some(RightEditor::Chapter(copinote::editor::ChapterEditor::new(
        "docs".to_owned(),
        "guide".to_owned(),
        "chapters/notes.md".to_owned(),
        sample,
    )));
    app.right_panel = RightPanelView::Edit;
    app.focus = Focus::RightPanel;

    let pos = |app: &App| match app.active_editor.as_ref().unwrap() {
        RightEditor::Chapter(ch) => (ch.row, ch.col),
        _ => panic!("expected ChapterEditor"),
    };

    assert_eq!(pos(&app), (0, 0)); // 'a' in alpha

    // w -> beta, 2w -> ':' (punct token), w -> gamma
    app.handle_key_event(key(KeyCode::Char('w')));
    assert_eq!(pos(&app), (0, 6));
    app.handle_key_event(key(KeyCode::Char('2')));
    app.handle_key_event(key(KeyCode::Char('w')));
    assert_eq!(pos(&app), (0, 12)); // 'gamma' (skips ':' via count 2: ':' then 'gamma')

    // w from gamma crosses empty line (row 1, col 0), next w lands on 'delta' (row 2, col 0)
    app.handle_key_event(key(KeyCode::Char('w')));
    assert_eq!(pos(&app), (1, 0));
    app.handle_key_event(key(KeyCode::Char('w')));
    assert_eq!(pos(&app), (2, 0));
    app.handle_key_event(key(KeyCode::Char('w')));
    assert_eq!(pos(&app), (2, 6)); // 'epsilon'

    // b -> delta, b -> empty line, b -> gamma, 2b -> beta
    app.handle_key_event(key(KeyCode::Char('b')));
    assert_eq!(pos(&app), (2, 0));
    app.handle_key_event(key(KeyCode::Char('b')));
    assert_eq!(pos(&app), (1, 0));
    app.handle_key_event(key(KeyCode::Char('b')));
    assert_eq!(pos(&app), (0, 12));
    app.handle_key_event(key(KeyCode::Char('2')));
    app.handle_key_event(key(KeyCode::Char('b')));
    assert_eq!(pos(&app), (0, 6)); // 'beta'

    // Clamps cleanly at (0, 0).
    app.handle_key_event(key(KeyCode::Char('9')));
    app.handle_key_event(key(KeyCode::Char('b')));
    assert_eq!(pos(&app), (0, 0));
}

#[test]
fn refresh_targets_focused_chapter_editor_and_reloads_clean_buffer() {
    use copinote::pdf::{AnnotationScanReport, ExtractedPdfAnnotation};

    struct AnnotMockBackend {
        page: PageBBoxes,
        annots: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl PdfBackend for AnnotMockBackend {
        fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
            Ok(1)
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
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(
                100,
                100,
                Rgba([255, 255, 255, 255]),
            ))
            .save(out_png)
            .unwrap();
            Ok(out_png.to_path_buf())
        }
        fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
            Ok(vec![self.page.clone()])
        }
        fn extract_annotations_report(&self, _pdf_path: &Path) -> PdfResult<AnnotationScanReport> {
            if self.annots.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(AnnotationScanReport {
                    annotations: vec![ExtractedPdfAnnotation {
                        page: 1,
                        subtype: "Underline".into(),
                        rects: vec![NormalizedRect::new(0.1, 0.1, 0.55, 0.13).unwrap()],
                        quote: "External underline quote".into(),
                        color: "yellow".into(),
                    }],
                    ..AnnotationScanReport::default()
                })
            } else {
                Ok(AnnotationScanReport::default())
            }
        }
    }

    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let has_annot = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let backend = Arc::new(AnnotMockBackend {
        page: sample_page(1),
        annots: Arc::clone(&has_annot),
    });
    let mut app = App::with_pdf_backend(repo, backend).unwrap();

    execute_raw(&mut app, "/project Alpha");
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 v1").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/project Other");

    // Open Alpha's chapter in the right-panel editor while keeping Browser cursor on `Other`.
    app.expand_dom("alpha", "paper");
    app.reload_tree().unwrap();
    app.focus = Focus::Browser;
    let ch_content = app
        .repo()
        .load_chapter("alpha", "paper", "chapters/main.md")
        .unwrap();
    app.active_editor = Some(RightEditor::Chapter(copinote::editor::ChapterEditor::new(
        "alpha".to_owned(),
        "paper".to_owned(),
        "chapters/main.md".to_owned(),
        &ch_content,
    )));
    app.right_panel = RightPanelView::Edit;
    app.select_project("other");
    app.focus = Focus::RightPanel; // Focused inside ChapterEditor, not Browser!

    // External annotation appears; /refresh must resolve ChapterEditor's DOM (alpha/paper).
    has_annot.store(true, std::sync::atomic::Ordering::SeqCst);
    copinote::command::handlers::execute_raw(&mut app, "/refresh");

    let anns = app.repo().load_annotations("alpha", "paper").unwrap();
    assert_eq!(anns.underlines.len(), 1);
    assert_eq!(anns.underlines[0].quote, "External underline quote");

    // Clean ChapterEditor buffer should be reloaded with the new quote.
    let editor_md = match app.active_editor.as_ref().unwrap() {
        RightEditor::Chapter(ch) => ch.to_markdown(),
        _ => panic!("expected ChapterEditor"),
    };
    assert!(editor_md.contains("External underline quote"));
}

#[test]
fn open_pdf_shows_live_note_with_normal_insert_and_i_enters_pdf_insert_mode() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Study");
    let pdf_path = dir.path().join("book.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 book").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));

    // Running `/details` on a PDF opens the PDF in the right panel while keeping Browser on the left.
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert_eq!(app.focus, Focus::RightPanel);

    // `/edit` in read-only PDF Normal mode enters PDF INSERT (underline) mode.
    execute_raw(&mut app, "/edit");
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 28)).unwrap();
    terminal
        .draw(|frame| copinote::ui::render(frame, &mut app))
        .unwrap();
    let pdf_insert_screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(pdf_insert_screen.contains("[INSERT]"));
    assert!(pdf_insert_screen.contains(" INSERT "));
    assert!(pdf_insert_screen.contains("Browser"));

    // Esc and Tab do NOT exit PDF INSERT; :q exits back to read-only NORMAL.
    app.handle_key_event(key(KeyCode::Esc));
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    app.handle_key_event(key(KeyCode::Tab));
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert_eq!(app.focus, Focus::RightPanel);
    execute_raw(&mut app, ":q");
    assert!(!app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert!(app.has_open_pdf());

    // Dirty PDF annotate: :q warns, :q! discards & exits annotate while keeping PDF open.
    execute_raw(&mut app, "/edit");
    app.pdf_viewer.as_mut().unwrap().dirty = true;
    execute_raw(&mut app, ":q");
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.active);
    execute_raw(&mut app, ":q!");
    assert!(!app.pdf_viewer.as_ref().unwrap().annotate.active);
    assert!(!app.pdf_viewer.as_ref().unwrap().dirty);
    assert!(app.has_open_pdf());

    // Open the chapter note in the left panel via `/details`, then Tab switches RightPanel <-> LiveNote.
    app.select_chapter("study", "book", "chapters/main.md");
    execute_raw(&mut app, "/details");
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Note);
    assert_eq!(app.focus, Focus::LiveNote);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::LiveNote);

    // Live Note shows NORMAL (not VIM NORMAL) and is strictly read-only (j/k only; `i` ignored).
    terminal
        .draw(|frame| copinote::ui::render(frame, &mut app))
        .unwrap();
    let live_screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(live_screen.contains(" NORMAL "));
    assert!(live_screen.contains("[NORMAL]"));
    assert!(!live_screen.contains("VIM NORMAL"));

    app.handle_key_event(key(KeyCode::Char('j')));
    assert_eq!(app.live_note.as_ref().unwrap().row, 1);
    app.handle_key_event(key(KeyCode::Char('k')));
    assert_eq!(app.live_note.as_ref().unwrap().row, 0);
    // Non-j/k edit keys are ignored inside read-only Live Note.
    app.handle_key_event(key(KeyCode::Char('d')));
    app.handle_key_event(key(KeyCode::Char('d')));
    assert!(!app.live_note.as_ref().unwrap().dirty);

    // Pressing `i` in Live Note queues the external editor with the current 1-based line number.
    app.handle_key_event(key(KeyCode::Char('j')));
    execute_raw(&mut app, "/edit");
    let req = app
        .pending_external_edit
        .take()
        .expect("expected external edit from Live Note");
    assert_eq!(req.line, Some(2));
    assert!(req.path.ends_with("chapters/main.md"));
    fs::write(&req.path, "---\npage: 1\n---\n\n# main\nQuick note\n").unwrap();
    app.finish_external_edit(&req);
    assert!(app
        .live_note
        .as_ref()
        .unwrap()
        .to_markdown()
        .contains("Quick note"));
    assert!(!app.is_dirty());

    let saved = app
        .repo()
        .load_chapter("study", "book", "chapters/main.md")
        .unwrap();
    assert!(saved.contains("Quick note"));
}

#[test]
fn pdf_visual_x_removes_overlapping_annotations_staged_and_persisted() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Reading");
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    execute_raw(&mut app, "/chapter Notes");
    app.open_dom_pdf("reading", "paper");
    app.pdf_goto_page(2);
    app.focus = Focus::RightPanel;

    // Enter PDF annotate mode and underline "Consensus requires" (row 0, words 0..=1).
    execute_raw(&mut app, "/edit");
    app.handle_key_event(key(KeyCode::Char('v')));
    app.handle_key_event(key(KeyCode::Char('l')));
    app.handle_key_event(key(KeyCode::Char('u')));
    // Also underline a separate word on the next line ("fault tolerance" -> stays untouched).
    app.handle_key_event(key(KeyCode::Char('j')));
    app.handle_key_event(key(KeyCode::Char('h')));
    app.handle_key_event(key(KeyCode::Char('u')));
    execute_raw(&mut app, ":w");

    let anns_before = app.repo().load_annotations("reading", "paper").unwrap();
    assert_eq!(anns_before.underlines.len(), 2);
    let kept_quote = anns_before.underlines[1].quote.clone();
    let ch_before = app
        .repo()
        .load_chapter("reading", "paper", "chapters/main.md")
        .unwrap();
    assert!(ch_before.contains("> Consensus requires"));

    // Move back up to row 0, select visually across "Consensus", and press `x` to remove.
    app.handle_key_event(key(KeyCode::Char('k')));
    app.handle_key_event(key(KeyCode::Char('v')));
    app.handle_key_event(key(KeyCode::Char('l')));
    // `d` no longer removes annotations in PDF Visual mode.
    app.handle_key_event(key(KeyCode::Char('d')));
    assert!(!app.pdf_viewer.as_ref().unwrap().dirty);
    app.handle_key_event(key(KeyCode::Char('x')));

    // Removal is staged in memory; disk still has both underlines until :w.
    assert!(app.pdf_viewer.as_ref().unwrap().dirty);
    assert!(app.pdf_viewer.as_ref().unwrap().annotate.visual_anchor.is_none());
    assert_eq!(
        app.pdf_viewer
            .as_ref()
            .unwrap()
            .pending_annotations
            .as_ref()
            .unwrap()
            .underlines
            .len(),
        1
    );
    assert_eq!(
        app.repo().load_annotations("reading", "paper").unwrap().underlines.len(),
        2
    );

    // :q! discards staged removal.
    execute_raw(&mut app, ":q!");
    assert_eq!(
        app.repo().load_annotations("reading", "paper").unwrap().underlines.len(),
        2
    );

    // Re-open, select row 0 again, press `x`, and :w persists removal + strips chapter quote.
    app.open_dom_pdf("reading", "paper");
    app.pdf_goto_page(2);
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/edit");
    app.handle_key_event(key(KeyCode::Char('v')));
    app.handle_key_event(key(KeyCode::Char('l')));
    app.handle_key_event(key(KeyCode::Char('x')));
    execute_raw(&mut app, ":w");

    let anns_after = app.repo().load_annotations("reading", "paper").unwrap();
    assert_eq!(anns_after.underlines.len(), 1);
    assert_eq!(anns_after.underlines[0].quote, kept_quote);
    let ch_after = app
        .repo()
        .load_chapter("reading", "paper", "chapters/main.md")
        .unwrap();
    assert!(!ch_after.contains("> Consensus requires"));
    assert!(ch_after.contains(&format!("> {kept_quote}")));
}

#[test]
fn pdf_annotate_keeps_cursor_in_viewport_instead_of_jumping_to_top() {
    use copinote::editor::PdfAnnotateState;
    use copinote::pdf::{LineBox, PageBBoxes, WordBox};

    let page = PageBBoxes {
        page: 1,
        width_pt: 100.0,
        height_pt: 400.0,
        lines: vec![
            LineBox {
                rect: NormalizedRect::new(0.1, 0.05, 0.8, 0.10).unwrap(),
                words: vec![WordBox {
                    text: "Top".to_owned(),
                    rect: NormalizedRect::new(0.1, 0.05, 0.4, 0.10).unwrap(),
                }],
            },
            LineBox {
                rect: NormalizedRect::new(0.1, 0.45, 0.8, 0.50).unwrap(),
                words: vec![
                    WordBox {
                        text: "Middle".to_owned(),
                        rect: NormalizedRect::new(0.1, 0.45, 0.4, 0.50).unwrap(),
                    },
                    WordBox {
                        text: "Word".to_owned(),
                        rect: NormalizedRect::new(0.45, 0.45, 0.8, 0.50).unwrap(),
                    },
                ],
            },
            LineBox {
                rect: NormalizedRect::new(0.1, 0.80, 0.8, 0.85).unwrap(),
                words: vec![WordBox {
                    text: "Bottom".to_owned(),
                    rect: NormalizedRect::new(0.1, 0.80, 0.4, 0.85).unwrap(),
                }],
            },
        ],
    };

    // Cursor at top (0, 0), scrolled to bottom [0.7, 1.0] -> snaps to line 2 ("Bottom").
    let mut state = PdfAnnotateState::default();
    state.ensure_cursor_in_viewport(&page, 0.7, 1.0);
    assert_eq!((state.line_idx, state.word_idx), (2, 0));

    // Cursor already visible at (1, 1) inside [0.3, 0.7] -> stays untouched!
    state.line_idx = 1;
    state.word_idx = 1;
    state.ensure_cursor_in_viewport(&page, 0.3, 0.7);
    assert_eq!((state.line_idx, state.word_idx), (1, 1));

    // Entering PDF annotate mode (`i`) while scrolled down does not yank `scroll_px` to top.
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Read");
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    {
        let viewer = app.pdf_viewer.as_mut().unwrap();
        viewer.max_scroll_px = 180;
        viewer.scroll_px = 160;
        viewer.current_bboxes = Some(page);
    }
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/edit");
    let viewer = app.pdf_viewer.as_ref().unwrap();
    assert!(viewer.annotate.active);
    assert!(viewer.scroll_px > 0, "scroll_px should not jump back to 0");
    assert_eq!(viewer.annotate.line_idx, 2);
}

#[test]
fn gg_count_g_bottom_g_and_dollar_in_note_and_pdf_edit_modes() {
    let (dir, mut app) = setup_mock_app();
    execute_raw(&mut app, "/project Read");
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 mock").unwrap();
    execute_raw(&mut app, &format!("/open {}", pdf_path.display()));
    let dom = app.repo().list_doms("read").unwrap().remove(0);
    let ch = app.repo().create_chapter("read", &dom.slug, "notes").unwrap();
    app.repo()
        .save_chapter(
            "read",
            &dom.slug,
            &ch.rel_path,
            "Line 1\nLine 2 hello\nLine 3\nLine 4\nLine 5\n",
        )
        .unwrap();

    // 1) Note editing (Normal & Visual): gg, <number>G, G, $.
    app.open_chapter_details("read", &dom.slug, &ch.rel_path, "notes");
    let ch_content = app
        .repo()
        .load_chapter("read", &dom.slug, &ch.rel_path)
        .unwrap();
    app.active_editor = Some(RightEditor::Chapter(copinote::editor::ChapterEditor::new(
        "read".to_owned(),
        dom.slug.clone(),
        ch.rel_path.clone(),
        &ch_content,
    )));
    app.focus = Focus::LiveNote;
    assert!(app.is_editing_in_focus_mode());

    let pos = |app: &App| match app.active_editor.as_ref().unwrap() {
        RightEditor::Chapter(c) | RightEditor::Note(c) => (c.row, c.col),
        _ => panic!("expected chapter/note editor"),
    };

    app.handle_key_event(key(KeyCode::Char('G')));
    assert_eq!(pos(&app).0, 4);
    app.handle_key_event(key(KeyCode::Char('g')));
    app.handle_key_event(key(KeyCode::Char('g')));
    assert_eq!(pos(&app).0, 0);
    app.handle_key_event(key(KeyCode::Char('2')));
    app.handle_key_event(key(KeyCode::Char('G')));
    assert_eq!(pos(&app).0, 1);
    app.handle_key_event(key(KeyCode::Char('$')));
    assert_eq!(pos(&app), (1, "Line 2 hello".len() - 1));
    // Clamps past EOF.
    app.handle_key_event(key(KeyCode::Char('9')));
    app.handle_key_event(key(KeyCode::Char('9')));
    app.handle_key_event(key(KeyCode::Char('G')));
    assert_eq!(pos(&app).0, 4);

    // Visual mode: 3G jumps to line 3 (row 2).
    app.handle_key_event(key(KeyCode::Char('v')));
    app.handle_key_event(key(KeyCode::Char('3')));
    app.handle_key_event(key(KeyCode::Char('G')));
    assert_eq!(pos(&app).0, 2);
    app.handle_key_event(key(KeyCode::Esc));
    execute_raw(&mut app, ":q");

    // 2) PDF editing (annotate/INSERT): gg, <number>G, G, $.
    let make_line = |y: f64, words: &[&str]| LineBox {
        rect: NormalizedRect::new(0.1, y, 0.8, y + 0.05).unwrap(),
        words: words
            .iter()
            .enumerate()
            .map(|(i, w)| WordBox {
                text: (*w).to_owned(),
                rect: NormalizedRect::new(0.1 + i as f64 * 0.2, y, 0.25 + i as f64 * 0.2, y + 0.05)
                    .unwrap(),
            })
            .collect(),
    };
    let page = PageBBoxes {
        page: 1,
        width_pt: 600.0,
        height_pt: 800.0,
        lines: vec![
            make_line(0.1, &["alpha", "beta", "gamma"]),
            make_line(0.25, &["one", "two"]),
            make_line(0.4, &["foo", "bar", "baz", "qux"]),
            make_line(0.55, &["last", "word"]),
        ],
    };
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, "/edit");
    app.pdf_viewer.as_mut().unwrap().current_bboxes = Some(page);

    app.handle_key_event(key(KeyCode::Char('G')));
    let v = app.pdf_viewer.as_ref().unwrap();
    assert_eq!((v.annotate.line_idx, v.annotate.word_idx), (3, 0));

    app.handle_key_event(key(KeyCode::Char('g')));
    app.handle_key_event(key(KeyCode::Char('g')));
    let v = app.pdf_viewer.as_ref().unwrap();
    assert_eq!((v.annotate.line_idx, v.annotate.word_idx), (0, 0));

    app.handle_key_event(key(KeyCode::Char('3')));
    app.handle_key_event(key(KeyCode::Char('G')));
    let v = app.pdf_viewer.as_ref().unwrap();
    assert_eq!((v.annotate.line_idx, v.annotate.word_idx), (2, 0));

    app.handle_key_event(key(KeyCode::Char('$')));
    let v = app.pdf_viewer.as_ref().unwrap();
    assert_eq!((v.annotate.line_idx, v.annotate.word_idx), (2, 3));

    // Past-EOF count clamps cleanly to the last line.
    app.handle_key_event(key(KeyCode::Char('9')));
    app.handle_key_event(key(KeyCode::Char('G')));
    let v = app.pdf_viewer.as_ref().unwrap();
    assert_eq!((v.annotate.line_idx, v.annotate.word_idx), (3, 0));
}
