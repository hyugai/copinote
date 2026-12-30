use std::fs;

use copinote::app::{App, EntityRef, Focus, Mode, format_gutter_cell};
use copinote::config::Config;
use copinote::storage::Repository;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tempfile::TempDir;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn setup_app_with_projects(count: usize) -> (TempDir, App) {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    for i in 1..=count {
        repo.create_project(&format!("Project {i:02}"), "").unwrap();
    }
    let app = App::new(repo).unwrap();
    (dir, app)
}

#[test]
fn vim_j_k_count_gg_g_and_esc() {
    let (_dir, mut app) = setup_app_with_projects(8);
    assert_eq!(app.cursor, 0);

    app.handle_key_event(key(KeyCode::Char('j')));
    assert_eq!(app.cursor, 1);

    // 4j moves down 4 lines.
    app.handle_key_event(key(KeyCode::Char('4')));
    assert_eq!(app.count_buffer, "4");
    app.handle_key_event(key(KeyCode::Char('j')));
    assert_eq!(app.cursor, 5);
    assert!(app.count_buffer.is_empty());

    // 12j clamps to last row (index 7).
    app.handle_key_event(key(KeyCode::Char('1')));
    app.handle_key_event(key(KeyCode::Char('2')));
    app.handle_key_event(key(KeyCode::Char('j')));
    assert_eq!(app.cursor, 7);

    // 3k moves up 3 lines.
    app.handle_key_event(key(KeyCode::Char('3')));
    app.handle_key_event(key(KeyCode::Char('k')));
    assert_eq!(app.cursor, 4);

    // Esc clears pending count without moving.
    app.handle_key_event(key(KeyCode::Char('5')));
    app.handle_key_event(key(KeyCode::Esc));
    assert!(app.count_buffer.is_empty());
    assert_eq!(app.cursor, 4);

    // gg jumps to top, G jumps to bottom.
    app.handle_key_event(key(KeyCode::Char('g')));
    assert!(app.pending_g);
    app.handle_key_event(key(KeyCode::Char('g')));
    assert_eq!(app.cursor, 0);
    assert!(!app.pending_g);

    app.handle_key_event(key(KeyCode::Char('G')));
    assert_eq!(app.cursor, 7);
}

#[test]
fn leading_zero_does_not_start_count() {
    let (_dir, mut app) = setup_app_with_projects(3);
    app.handle_key_event(key(KeyCode::Char('0')));
    assert!(app.count_buffer.is_empty());

    // '10' is valid.
    app.handle_key_event(key(KeyCode::Char('1')));
    app.handle_key_event(key(KeyCode::Char('0')));
    assert_eq!(app.count_buffer, "10");
}

#[test]
fn relative_line_number_gutter_left_indents_current_row() {
    let total = 5;
    let cursor = 2;

    let r0 = format_gutter_cell(0, cursor, total);
    let r1 = format_gutter_cell(1, cursor, total);
    let r2 = format_gutter_cell(2, cursor, total);
    let r3 = format_gutter_cell(3, cursor, total);
    let r4 = format_gutter_cell(4, cursor, total);

    assert!(!r0.is_current && r0.text == "  2 ");
    assert!(!r1.is_current && r1.text == "  1 ");
    assert!(r2.is_current && r2.text == "3   ");
    assert!(!r3.is_current && r3.text == "  1 ");
    assert!(!r4.is_current && r4.text == "  2 ");

    // Current line starts at column 0; non-current rows are indented right.
    assert!(r2.text.starts_with('3'));
    assert!(r1.text.starts_with(' '));
}

#[test]
fn expand_collapse_and_tab_focus_cycling() {
    let (dir, mut app) = setup_app_with_projects(1);
    let pdf_path = dir.path().join("paper.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 test").unwrap();

    let dom = app
        .repo()
        .create_dom_from_pdf("project-01", "Paper", &pdf_path, 4)
        .unwrap();
    app.repo()
        .create_chapter("project-01", &dom.slug, "Intro")
        .unwrap();
    app.reload_tree().unwrap();

    assert_eq!(app.nodes.len(), 1);
    assert!(matches!(app.selected_entity(), Some(EntityRef::Project { .. })));

    // Expand project with Enter, collapse with Enter, re-expand with l.
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 2);
    assert!(matches!(app.nodes[1].entity, EntityRef::Pdf { .. }));
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 1);
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.nodes.len(), 2);
    // l is idempotent (stays expanded).
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.nodes.len(), 2);

    // Move to PDF and toggle with Enter -> expands chapter, Enter again collapses.
    app.handle_key_event(key(KeyCode::Char('j')));
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 3);
    assert!(matches!(app.nodes[1].entity, EntityRef::Pdf { .. }));
    assert!(matches!(app.nodes[2].entity, EntityRef::Chapter { .. }));
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 2);
    // Expand again for chapter h test.
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 3);

    // Move to chapter and press h -> jumps to parent PDF.
    app.cursor = 2;
    app.handle_key_event(key(KeyCode::Char('h')));
    assert!(matches!(app.selected_entity(), Some(EntityRef::Pdf { .. })));

    // Collapse PDF -> hides chapters.
    app.handle_key_event(key(KeyCode::Char('h')));
    assert_eq!(app.nodes.len(), 2);

    // Pressing h on collapsed PDF jumps back to parent Project.
    app.handle_key_event(key(KeyCode::Char('h')));
    assert!(matches!(app.selected_entity(), Some(EntityRef::Project { .. })));

    // Tab skips hidden RightPanel on startup.
    assert_eq!(app.focus, Focus::Browser);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::Browser);

    // Editing a note queues the external editor (`$EDITOR`, fallback `vim`) without leaving Browser.
    app.repo().create_note("project-01", None, "Scratch").unwrap();
    app.reload_tree().unwrap();
    app.select_note("project-01", "notes/scratch.md");
    app.edit_selected_entity();
    let req = app
        .pending_external_edit
        .take()
        .expect("expected external edit request for note");
    assert!(req.path.ends_with("notes/scratch.md"));
    assert_eq!(app.focus, Focus::Browser);
    assert!(!app.has_right_panel());

    // Once right panel is open (PDF viewer via /details), Browser stays on left; Tab toggles Browser <-> RightPanel.
    app.select_pdf("project-01", &dom.slug);
    app.open_dom_pdf("project-01", &dom.slug);
    assert!(app.has_right_panel());
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::Browser);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(!app.has_right_panel());

    // Pressing / enters Command mode.
    app.handle_key_event(key(KeyCode::Char('/')));
    assert_eq!(app.mode, Mode::Command);
    app.handle_key_event(key(KeyCode::Esc));
    assert_eq!(app.mode, Mode::Normal);
}

#[test]
fn enter_on_chapter_locks_browser_tab_toggles_live_and_pdf_esc_returns_to_browser() {
    let (dir, mut app) = setup_app_with_projects(1);
    let pdf_path = dir.path().join("paper.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("project-01", "Paper", &pdf_path, 3)
        .unwrap();
    let ch = app
        .repo()
        .create_chapter("project-01", &dom.slug, "Intro")
        .unwrap();
    app.expand_project("project-01");
    app.expand_dom("project-01", &dom.slug);
    app.reload_tree().unwrap();
    app.select_chapter("project-01", &dom.slug, &ch.rel_path);

    // Opening chapter details shows left LiveNote + right PDF.
    app.open_chapter_details("project-01", &dom.slug, &ch.rel_path, "Intro");
    assert!(app.is_focus_mode());
    assert!(!app.show_floating_browser);
    assert!(app.has_right_panel());
    assert_eq!(app.focus, Focus::LiveNote);

    // Tab toggles strictly between RightPanel and LiveNote (never Browser).
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::LiveNote);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::LiveNote);

    // `ff` from LiveNote opens the floating chapter Browser window scoped to the open PDF.
    app.handle_key_event(key(KeyCode::Char('f')));
    app.handle_key_event(key(KeyCode::Char('f')));
    assert!(app.show_floating_browser);
    assert_eq!(app.focus, Focus::Browser);
    assert_eq!(app.mode, Mode::Normal);

    // Esc inside floating browser closes the popup and restores the column that opened it (`LiveNote`).
    app.handle_key_event(key(KeyCode::Esc));
    assert!(!app.show_floating_browser);
    assert_eq!(app.focus, Focus::LiveNote);
    assert!(app.has_right_panel());

    // Tab to RightPanel (PDF), then `ff` opens global PDF content search; Esc restores RightPanel.
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.focus, Focus::RightPanel);
    app.handle_key_event(key(KeyCode::Char('f')));
    app.handle_key_event(key(KeyCode::Char('f')));
    assert_eq!(app.mode, Mode::FuzzySearch);
    assert!(app.focus_content_search);
    app.handle_key_event(key(KeyCode::Esc));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.focus_content_search);
    assert_eq!(app.focus, Focus::RightPanel);
    assert!(app.is_focus_mode());

    // Esc in right-panel PDF viewer closes the right PDF panel; Esc in left LiveNote returns to Browser.
    app.handle_key_event(key(KeyCode::Esc));
    assert!(!app.has_right_panel());
    assert!(app.is_note_in_left_panel());
    assert_eq!(app.focus, Focus::LiveNote);

    app.handle_key_event(key(KeyCode::Esc));
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert_eq!(app.focus, Focus::Browser);

    // Now both panels are back to Browser; `q` quits the app.
    assert!(!app.has_right_panel());
    assert!(!app.show_floating_browser);
    assert_eq!(app.focus, Focus::Browser);
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(app.should_quit);
}

#[test]
fn nested_projects_render_recursively_and_h_jumps_to_parent_project() {
    let (_dir, mut app) = setup_app_with_projects(0);
    app.repo().create_project("Research", "").unwrap();
    app.repo()
        .create_project_under("Quantum", "", Some("research"))
        .unwrap();
    app.repo()
        .create_project_under("Circuits", "", Some("quantum"))
        .unwrap();
    app.reload_tree().unwrap();

    // Initially only root project is visible at depth 0.
    assert_eq!(app.nodes.len(), 1);
    assert!(app.nodes[0].expandable);

    // Expand Research -> Quantum visible at depth 1.
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.nodes.len(), 2);
    assert_eq!(app.nodes[1].depth, 1);

    // Move to Quantum, expand -> Circuits visible at depth 2.
    app.handle_key_event(key(KeyCode::Char('j')));
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.nodes.len(), 3);
    assert_eq!(app.nodes[2].depth, 2);

    // Move to Circuits, press `h` -> jumps to parent Quantum.
    app.handle_key_event(key(KeyCode::Char('j')));
    app.handle_key_event(key(KeyCode::Char('h')));
    assert!(matches!(
        app.selected_entity(),
        Some(EntityRef::Project { slug, .. }) if slug == "quantum"
    ));

    // Press `h` collapses Quantum, second `h` jumps to Research.
    app.handle_key_event(key(KeyCode::Char('h')));
    assert_eq!(app.nodes.len(), 2);
    app.handle_key_event(key(KeyCode::Char('h')));
    assert!(matches!(
        app.selected_entity(),
        Some(EntityRef::Project { slug, .. }) if slug == "research"
    ));
}

#[test]
fn nested_chapter_notes_expand_collapse_and_jump_to_parent() {
    let (dir, mut app) = setup_app_with_projects(1);
    let pdf_path = dir.path().join("book.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("project-01", "Book", &pdf_path, 5)
        .unwrap();
    app.repo()
        .create_structured_chapter_at_rel(
            "project-01",
            &dom.slug,
            "chapters/intro.md",
            "Intro",
            1,
            &[],
        )
        .unwrap();
    app.repo()
        .create_structured_chapter_at_rel(
            "project-01",
            &dom.slug,
            "chapters/intro/background.md",
            "Background",
            2,
            &[],
        )
        .unwrap();
    app.expand_project("project-01");
    app.expand_dom("project-01", &dom.slug);
    app.reload_tree().unwrap();

    // Only top-level chapter is shown initially, marked expandable.
    assert_eq!(app.nodes.len(), 3); // project, pdf, intro.md
    assert!(app.nodes[2].expandable);
    assert!(!app.nodes[2].expanded);

    // Move to intro.md: Enter toggles expand/collapse (does NOT open Focus Mode).
    app.cursor = 2;
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 4);
    assert!(!app.is_focus_mode());
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.nodes.len(), 3);
    assert!(!app.is_focus_mode());

    // Press `l` to expand -> background.md appears at depth + 1.
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.nodes.len(), 4);
    assert_eq!(app.nodes[3].depth, app.nodes[2].depth + 1);

    // Enter on leaf background.md opens right PDF at page 2 without opening the left note panel.
    app.cursor = 3;
    app.handle_key_event(key(KeyCode::Enter));
    assert!(app.has_open_pdf());
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(!app.has_open_pdf());
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);

    // Move to background.md, `h` jumps to intro.md, `h` collapses intro.md.
    app.cursor = 3;
    app.handle_key_event(key(KeyCode::Char('h')));
    assert!(matches!(
        app.selected_entity(),
        Some(EntityRef::Chapter { rel_path, .. }) if rel_path == "chapters/intro.md"
    ));
    app.handle_key_event(key(KeyCode::Char('h')));
    assert_eq!(app.nodes.len(), 3);
}
