use copinote::app::{App, EntityRef, Mode, RightPanelView};
use copinote::command::{autocomplete_candidate, suggest_commands};
use copinote::config::Config;
use copinote::storage::Repository;
use copinote::ui;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};
use tempfile::TempDir;

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn renders_collapsible_layout_gutter_split_and_icons() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project("Beta", "").unwrap();
    repo.create_project("Gamma", "").unwrap();

    let mut app = App::new(repo).unwrap();
    // Move cursor to second row (absolute line 2: "Beta").
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();

    let screen = buffer_text(&terminal);
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    assert!(screen.contains("Browser (Normal)"));
    assert!(!screen.contains("Live Preview"));
    assert!(screen.contains("Alpha"));
    assert!(screen.contains("Beta"));
    assert!(screen.contains("Gamma"));
    assert!(screen.contains(" NORMAL "));
    assert!(screen.contains(" Command "));
    // Full width and full workspace height when right panel is hidden.
    let first_line: String = screen.lines().next().unwrap().chars().collect();
    assert_eq!(first_line.chars().nth(99), Some('┐'));
    let browser_bottom_line: String = screen.lines().nth(19).unwrap().chars().collect();
    assert_eq!(browser_bottom_line.chars().next(), Some('└'));
    assert_eq!(browser_bottom_line.chars().nth(99), Some('┘'));

    // Nerd Font empty-folder icon, no fold triangles.
    assert!(screen.contains('\u{f114}'));
    assert!(!screen.contains('▾'));
    assert!(!screen.contains('▸'));

    let buf = terminal.backend().buffer();
    // Inside Browser block (border at x=0, y=0): inner rows start at x=1, y=1.
    // Row 0 (y=1): relative "  1 " -> digit '1' at x=3.
    // Row 1 (y=2): current "2   " -> digit '2' left-indented at x=1, yellow+bold, no DarkGray bg.
    assert_eq!(buf[(1, 1)].symbol(), " ");
    assert_eq!(buf[(3, 1)].symbol(), "1");

    let cur_cell = &buf[(1, 2)];
    assert_eq!(cur_cell.symbol(), "2");
    assert_eq!(cur_cell.fg, Color::Yellow);
    assert!(cur_cell.modifier.contains(Modifier::BOLD));
    assert_ne!(cur_cell.bg, Color::DarkGray);

    // Highlight background starts after the 4-column gutter (at x=5).
    assert_eq!(buf[(5, 2)].bg, Color::DarkGray);

    assert_eq!(buf[(1, 3)].symbol(), " ");
    assert_eq!(buf[(3, 3)].symbol(), "1");
}

#[test]
fn renders_command_box_autocomplete_and_inline_delete() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Notes", "").unwrap();
    let mut app = App::new(repo).unwrap();

    // Longest-match-first autocomplete requires leading '/'.
    assert_eq!(autocomplete_candidate("/pr"), Some("project"));
    assert_eq!(autocomplete_candidate("/p"), Some("project"));
    assert_eq!(autocomplete_candidate("pr"), None);
    assert_eq!(autocomplete_candidate("/q"), None);
    let p_matches: Vec<&str> = suggest_commands("/p")
        .into_iter()
        .map(|(u, _)| u.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(p_matches, vec!["project", "pdf"]);

    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    assert_eq!(app.command_input, "/");
    assert_eq!(app.command_cursor, 1);

    let backend = TestBackend::new(90, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    // Leading '/' renders with White foreground and can be deleted with Backspace.
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let slash_cell = &terminal.backend().buffer()[(1, 18)];
    assert_eq!(slash_cell.symbol(), "/");
    assert_eq!(slash_cell.fg, Color::White);
    app.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert_eq!(app.command_input, "");
    assert_eq!(app.command_cursor, 0);
    assert_eq!(app.mode, Mode::Command);

    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for ch in "pr".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }

    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();

    let screen = buffer_text(&terminal);
    assert!(screen.contains("Commands"));
    assert!(screen.contains("> /project"));
    assert!(screen.contains("/project"));

    // Enter completes the incomplete prefix instead of failing.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Command);
    assert_eq!(app.command_input, "/project ");
    assert_eq!(app.command_cursor, "/project ".len());

    // Cancel and trigger inline delete confirmation inside bottom Command box.
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for ch in "del".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmDelete);
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let del_screen = buffer_text(&terminal);
    assert!(del_screen.contains(" DELETE "));
    assert!(del_screen.contains("Confirm Delete"));
    assert!(del_screen.contains("Delete project 'Notes'"));
}

#[test]
fn renders_fuzzy_search_and_jumps_into_collapsed_nodes() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Systems", "").unwrap();
    let pdf_path = dir.path().join("raft.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("systems", "Raft Paper", &pdf_path, 1)
        .unwrap();
    repo.create_chapter("systems", &dom.slug, "Leader Election")
        .unwrap();

    let mut app = App::new(repo).unwrap();
    // Collapsed by default: only project row is visible.
    assert_eq!(app.nodes.len(), 1);

    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::FuzzySearch);

    let backend = TestBackend::new(90, 22);
    let mut terminal = Terminal::new(backend).unwrap();
    // Popup stays hidden while input is empty, keeping the FUZZY status badge visible.
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let empty_fuzzy_screen = buffer_text(&terminal);
    assert!(empty_fuzzy_screen.contains(" FUZZY "));
    assert!(!empty_fuzzy_screen.contains("Results ("));

    for ch in "leader".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let fuzzy_screen = buffer_text(&terminal);
    assert!(fuzzy_screen.contains("Results (1/1)"));
    assert!(fuzzy_screen.contains("leader-election"));
    assert!(fuzzy_screen.contains("Systems > Raft Paper"));

    // Enter jumps to chapter and auto-expands parent Project and DOM.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(matches!(
        app.selected_entity(),
        Some(EntityRef::Chapter { rel_path, .. }) if rel_path == "chapters/leader-election.md"
    ));
}

#[test]
fn renders_chapter_editor_vim_badge_and_quit_confirm() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Notes", "").unwrap();
    let pdf_path = dir.path().join("doc.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("notes", "Doc", &pdf_path, 1)
        .unwrap();
    repo.create_chapter("notes", &dom.slug, "Intro").unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_dom("notes", &dom.slug);
    app.reload_tree().unwrap();
    let ch_content = app
        .repo()
        .load_chapter("notes", &dom.slug, "chapters/intro.md")
        .unwrap();
    app.active_editor = Some(copinote::editor::RightEditor::Chapter(
        copinote::editor::ChapterEditor::new(
            "notes".to_owned(),
            dom.slug.clone(),
            "chapters/intro.md".to_owned(),
            &ch_content,
        ),
    ));
    app.right_panel = copinote::app::RightPanelView::Edit;
    app.focus = copinote::app::Focus::RightPanel;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.request_quit();

    let backend = TestBackend::new(110, 26);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();

    let screen = buffer_text(&terminal);
    assert!(screen.contains("chapters/intro.md* [VIM NORMAL]"));
    assert!(screen.contains("Unsaved Changes"));
}

#[test]
fn browser_visual_and_ctrl_q_block_select_and_delete() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("One", "").unwrap();
    repo.create_project("Two", "").unwrap();
    repo.create_project("Three", "").unwrap();
    let mut app = App::new(repo).unwrap();

    // v enters Visual mode, selects rows 0..=1, renders VIM VISUAL + Blue background.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Visual);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.browser_visual_range(), Some((0, 1)));

    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(screen.contains("VIM VISUAL"));
    assert!(screen.contains("Browser (Visual)"));
    assert_eq!(terminal.backend().buffer()[(5, 1)].bg, Color::Blue);
    assert_eq!(terminal.backend().buffer()[(5, 2)].bg, Color::Blue);
    assert_ne!(terminal.backend().buffer()[(5, 3)].bg, Color::Blue);

    // Ctrl+q toggles to Visual Block mode, d deletes both selected projects after confirm.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
    assert_eq!(app.mode, Mode::VisualBlock);
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("VIM V-BLOCK"));

    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmDelete);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.repo().list_projects().unwrap().len(), 1);
    assert_eq!(app.repo().list_projects().unwrap()[0].name, "Two");
}

#[test]
fn chapter_editor_visual_and_ctrl_q_block_yank_delete_paste() {
    use copinote::editor::{ChapterEditor, EditorVisualKind};

    let mut ed = ChapterEditor::new(
        "p".to_owned(),
        "d".to_owned(),
        "chapters/01.md".to_owned(),
        "abcdef\nghijkl\nmnopqr\n",
    );

    // Ctrl+q visual block deletes columns 1..=2 across lines 0..=2.
    ed.row = 0;
    ed.col = 1;
    ed.enter_visual(EditorVisualKind::Block);
    ed.move_down(2);
    ed.move_right();
    assert_eq!(ed.visual_span_for_row(0), Some((1, 3)));
    assert_eq!(ed.visual_span_for_row(2), Some((1, 3)));
    assert!(ed.delete_visual());
    assert_eq!(ed.lines, vec!["adef", "gjkl", "mpqr"]);
    assert!(ed.dirty);

    // Paste block back at column 1.
    ed.row = 0;
    ed.col = 1;
    assert!(ed.paste_register(true));
    assert_eq!(ed.lines, vec!["abcdef", "ghijkl", "mnopqr"]);

    // Character-wise Visual delete across line boundary.
    ed.row = 0;
    ed.col = 4;
    ed.enter_visual(EditorVisualKind::Char);
    ed.move_down(1);
    ed.col = 1;
    assert!(ed.delete_visual());
    assert_eq!(ed.lines, vec!["abcdijkl", "mnopqr"]);
}

#[test]
fn renders_remote_sync_indicator_states() {
    use copinote::remote::SyncStatus;

    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let mut app = App::new(repo).unwrap();
    let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();

    for (status, expected, expected_color) in [
        (SyncStatus::Unauthenticated, "[Local]", Color::Gray),
        (SyncStatus::Syncing, "[Syncing]", Color::Yellow),
        (SyncStatus::Synced, "[GDrive]", Color::Green),
        (SyncStatus::Offline, "[Local]", Color::Red),
    ] {
        app.sync_status = status;
        terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let status_y = buf.area.height - 4;
        let status_row: String = (0..buf.area.width)
            .map(|x| buf[(x, status_y)].symbol())
            .collect();
        let expected_prefix = format!(" NORMAL  {expected} ");
        assert!(
            status_row.starts_with(&expected_prefix),
            "expected status row to start with {expected_prefix:?}, got: {status_row:?}"
        );
        let idx = status_row[..status_row.find(expected).unwrap()]
            .chars()
            .count() as u16;
        assert_eq!(buf[(idx, status_y)].fg, expected_color);
        assert!(buf[(idx, status_y)].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn chapter_editor_soft_wraps_long_underlined_quote_with_continuation_gutter() {
    use copinote::editor::ChapterEditor;
    use ratatui::style::Style;

    let quote = "> A very long underlined sentence from a PDF that must wrap completely instead of getting clipped off at the right edge of the Live Note panel.";
    let ed = ChapterEditor::new(
        "p".to_owned(),
        "d".to_owned(),
        "chapters/intro.md".to_owned(),
        &format!("# Intro\n\n{quote}\n"),
    );

    let mut terminal = Terminal::new(TestBackend::new(40, 14)).unwrap();
    terminal
        .draw(|frame| {
            ui::editor::render_chapter_editor(
                frame,
                frame.area(),
                Style::default(),
                &ed,
                true,
                false,
            );
        })
        .unwrap();

    let screen = buffer_text(&terminal);
    // Current line in /edit chapter editor has no DarkGray background.
    assert_ne!(terminal.backend().buffer()[(5, 1)].bg, Color::DarkGray);

    // Current line in Live Note (is_live_note = true) has DarkGray background after the gutter.
    terminal
        .draw(|frame| {
            ui::editor::render_chapter_editor(
                frame,
                frame.area(),
                Style::default(),
                &ed,
                true,
                true,
            );
        })
        .unwrap();
    let live_buf = terminal.backend().buffer();
    assert_ne!(live_buf[(1, 1)].bg, Color::DarkGray);
    assert_eq!(live_buf[(5, 1)].bg, Color::DarkGray);
    assert_eq!(live_buf[(live_buf.area.width - 2, 1)].bg, Color::DarkGray);
    assert_ne!(live_buf[(5, 2)].bg, Color::DarkGray);
    let normalized: String = screen
        .lines()
        .map(|l| l.trim_matches(['│', '┌', '┐', '└', '┘', '─']).trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    // Beginning, middle, and end of the quote must all be visible across wrapped rows.
    for needle in [
        "A very long",
        "wrap completely",
        "clipped off",
        "Live Note panel.",
    ] {
        assert!(
            normalized.contains(needle),
            "expected wrapped text {needle:?} in:\n{screen}"
        );
    }
}

#[test]
fn normal_mode_deletion_dd_dw_d_end_and_browser_dd() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project("Beta", "").unwrap();
    let pdf_path = dir.path().join("doc.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("alpha", "Doc", &pdf_path, 1)
        .unwrap();
    repo.create_chapter("alpha", &dom.slug, "Intro").unwrap();
    repo.save_chapter(
        "alpha",
        &dom.slug,
        "chapters/intro.md",
        "one two three four\nsecond line\nthird line\n",
    )
    .unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_project("alpha");
    app.expand_dom("alpha", &dom.slug);
    app.reload_tree().unwrap();
    let ch_content = app
        .repo()
        .load_chapter("alpha", &dom.slug, "chapters/intro.md")
        .unwrap();
    app.active_editor = Some(copinote::editor::RightEditor::Chapter(
        copinote::editor::ChapterEditor::new(
            "alpha".to_owned(),
            dom.slug.clone(),
            "chapters/intro.md".to_owned(),
            &ch_content,
        ),
    ));
    app.right_panel = copinote::app::RightPanelView::Edit;
    app.focus = copinote::app::Focus::RightPanel;

    // dw deletes "one "
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    // D deletes from "two" to end of line -> ""
    app.handle_key_event(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));
    // 2dd deletes line 0 and line 1 ("", "second line"), leaving only "third line"
    app.handle_key_event(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Chapter(ch)) = app.active_editor.as_ref() else {
        panic!("expected chapter editor");
    };
    assert_eq!(ch.lines, vec!["third line"]);
    assert!(ch.dirty);

    // p pastes linewise below "third line"
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Chapter(ch)) = app.active_editor.as_ref() else {
        panic!("expected chapter editor");
    };
    assert_eq!(ch.lines, vec!["third line", "", "second line"]);

    // Browser Normal mode dd triggers inline ConfirmDelete without immediately deleting.
    app.focus = copinote::app::Focus::Browser;
    app.select_project("beta");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(app.pending_d);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(!app.pending_d);
    assert_eq!(app.mode, Mode::ConfirmDelete);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.repo().list_projects().unwrap().len(), 2);
}

#[test]
fn chapter_editor_inline_search_f_forward_f_backward_and_highlights() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Notes", "").unwrap();
    repo.create_note("notes", None, "Search").unwrap();
    repo.save_note(
        "notes",
        "notes/search.md",
        "alpha line\nbeta Alpha\ngamma line\ndelta ALPHA\n",
    )
    .unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_project("notes");
    app.reload_tree().unwrap();
    let note_content = app.repo().load_note("notes", "notes/search.md").unwrap();
    app.active_editor = Some(copinote::editor::RightEditor::Note(
        copinote::editor::ChapterEditor::new(
            "notes".to_owned(),
            String::new(),
            "notes/search.md".to_owned(),
            &note_content,
        ),
    ));
    app.right_panel = copinote::app::RightPanelView::Edit;
    app.focus = copinote::app::Focus::RightPanel;

    // Forward search with `f` + "alpha" + Enter -> jumps to row 1 col 5 ("Alpha").
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for c in "alpha".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("Search forward: alpha"));

    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Note(ch)) = app.active_editor.as_ref() else {
        panic!("expected note editor");
    };
    assert_eq!((ch.row, ch.col), (1, 5));

    // `n` jumps forward to row 3 col 6 ("ALPHA"), `N` jumps back to row 1 col 5.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Note(ch)) = app.active_editor.as_ref() else {
        panic!("expected note editor");
    };
    assert_eq!((ch.row, ch.col), (3, 6));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT));
    let Some(copinote::editor::RightEditor::Note(ch)) = app.active_editor.as_ref() else {
        panic!("expected note editor");
    };
    assert_eq!((ch.row, ch.col), (1, 5));

    // Backward search with `F` + "line" + Enter -> jumps to row 0 col 6 ("line").
    app.handle_key_event(KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT));
    for c in "line".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Note(ch)) = app.active_editor.as_ref() else {
        panic!("expected note editor");
    };
    assert_eq!((ch.row, ch.col), (0, 6));

    // Highlight renders Yellow background on matched token; Esc clears search.
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let buf = terminal.backend().buffer();
    assert!(
        (0..buf.area.height).any(|y| (0..buf.area.width).any(|x| buf[(x, y)].bg == Color::Yellow)),
        "expected yellow highlight for search match"
    );
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let Some(copinote::editor::RightEditor::Note(ch)) = app.active_editor.as_ref() else {
        panic!("expected note editor");
    };
    assert!(ch.search_query.is_empty());
}

#[test]
fn slash_during_edit_opens_global_note_search_and_jumps_to_line() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_note("alpha", None, "Source").unwrap();
    repo.save_note("alpha", "notes/source.md", "# Source\nplain line\n")
        .unwrap();
    repo.create_note("alpha", None, "Target").unwrap();
    repo.save_note(
        "alpha",
        "notes/target.md",
        "# Target\nintro\n> Needle quantum concept here\n",
    )
    .unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_project("alpha");
    app.reload_tree().unwrap();
    let src_content = app.repo().load_note("alpha", "notes/source.md").unwrap();
    app.active_editor = Some(copinote::editor::RightEditor::Note(
        copinote::editor::ChapterEditor::new(
            "alpha".to_owned(),
            String::new(),
            "notes/source.md".to_owned(),
            &src_content,
        ),
    ));
    app.right_panel = copinote::app::RightPanelView::Edit;
    app.focus = copinote::app::Focus::RightPanel;

    // Press `/` inside `/edit` -> enters global note-content search (NOT Command mode).
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::FuzzySearch);
    assert!(app.global_search_only);

    let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let empty_screen = buffer_text(&terminal);
    assert!(empty_screen.contains(" SEARCH "));
    assert!(empty_screen.contains("Global Note Search"));

    for c in "needle".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(screen.contains("target"));
    assert!(screen.contains(":3"));
    assert!(screen.contains("Needle quantum concept here"));

    // Enter queues external editor on target.md with 1-indexed line 3 hint.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.global_search_only);
    let req = app
        .pending_external_edit
        .take()
        .expect("expected external edit for target.md");
    assert_eq!(req.rel_path, "notes/target.md");
    assert_eq!(req.line, Some(3));
}

#[test]
fn focus_mode_shows_full_height_live_note_and_ff_floating_pdf_browser() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    repo.create_project("OtherProject", "").unwrap();
    repo.create_note("otherproject", None, "Secret Note").unwrap();

    let pdf_a = dir.path().join("alpha.pdf");
    std::fs::write(&pdf_a, b"%PDF-1.4 stub").unwrap();
    let dom_a = repo
        .create_dom_from_pdf("books", "Alpha", &pdf_a, 3)
        .unwrap();
    let ch1 = repo.create_chapter("books", &dom_a.slug, "First").unwrap();
    let ch2 = repo.create_chapter("books", &dom_a.slug, "Second").unwrap();

    let pdf_b = dir.path().join("beta.pdf");
    std::fs::write(&pdf_b, b"%PDF-1.4 stub").unwrap();
    let dom_b = repo.create_dom_from_pdf("books", "Beta", &pdf_b, 2).unwrap();
    repo.create_chapter("books", &dom_b.slug, "Unrelated")
        .unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_dom("books", &dom_a.slug);
    app.reload_tree().unwrap();
    app.select_chapter("books", &dom_a.slug, &ch1.rel_path);
    app.open_chapter_details("books", &dom_a.slug, &ch1.rel_path, "First");
    let mut terminal = Terminal::new(TestBackend::new(110, 26)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    // With chapter details open, Live Note fills left column, no docked Browser split visible.
    assert!(app.is_focus_mode());
    assert!(!app.show_floating_browser);
    assert!(!screen.contains("Browser (Normal)"));
    assert!(!screen.contains("Chapters — Alpha"));

    // Focus LiveNote (`note` pane), then press `ff` -> floating Browser opens showing ONLY Alpha's chapters.
    app.focus = copinote::app::Focus::LiveNote;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let popup_screen = buffer_text(&terminal);
    assert!(app.show_floating_browser);
    assert!(popup_screen.contains("Chapters — Alpha"));
    assert!(popup_screen.contains("first"));
    assert!(popup_screen.contains("second"));
    assert!(!popup_screen.contains("unrelated"));
    assert!(!popup_screen.contains("secret-note"));
    assert!(!popup_screen.contains("OtherProject"));
    // Floating popup must stay strictly within the left 40% column (never overlap right PDF panel).
    let buf = terminal.backend().buffer();
    let left_limit = (110u16 * 40) / 100;
    let popup_right = (0..110u16)
        .filter(|&x| (0..26u16).any(|y| buf[(x, y)].symbol() == "┐"))
        .find(|&x| x > 0 && x < 109)
        .unwrap_or(0);
    assert!(
        popup_right < left_limit,
        "expected floating popup right edge ({popup_right}) strictly inside left panel (< {left_limit})"
    );

    // Type fuzzy query inside floating Browser -> filters to matching chapter only.
    for ch in "sec".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let filtered_screen = buffer_text(&terminal);
    assert!(filtered_screen.contains("> sec"));
    assert!(filtered_screen.contains("(1/1)"));
    assert!(filtered_screen.contains("second"));
    let (_, filtered_nodes) = app.floating_pdf_chapter_nodes();
    assert_eq!(filtered_nodes.len(), 1);
    assert_eq!(filtered_nodes[0].entity.display_name(), "second");

    // Press Enter -> switches Live Note to second chapter and closes popup.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(!app.show_floating_browser);
    assert!(app.floating_query.is_empty());
    assert_eq!(
        app.live_note.as_ref().map(|n| n.rel_path.as_str()),
        Some(ch2.rel_path.as_str())
    );

    // Put chapter 2 on page 3, then press `ff` from LEFT column (`LiveNote`):
    // selecting chapter 1 must change ONLY the Live Note and leave PDF page at 3.
    repo_update_page(&app, "books", &dom_a.slug, &ch2.rel_path, 3);
    app.pdf_goto_page(3);
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 3);
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for ch in "fir".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);
    assert_eq!(
        app.live_note.as_ref().map(|n| n.rel_path.as_str()),
        Some(ch1.rel_path.as_str())
    );
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 3);
}

fn repo_update_page(app: &App, project: &str, dom: &str, rel_path: &str, page: usize) {
    let md = format!("---\npage: {page}\n---\n\n# Note\n");
    app.repo()
        .save_chapter(project, dom, rel_path, &md)
        .unwrap();
}

#[test]
fn live_note_shows_full_wrapped_last_line_when_scrolled_to_bottom() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = dir.path().join("alpha.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("books", "Alpha", &pdf_path, 2)
        .unwrap();
    let ch = repo.create_chapter("books", &dom.slug, "notes").unwrap();
    let long_tail = "> First wrapped segment followed by middle words and FINAL_SENTINEL_WORD.";
    let mut body = String::from("---\npage: 1\n---\n\n# Notes\n\n");
    for i in 1..=8 {
        body.push_str(&format!("Line {i}\n"));
    }
    body.push_str(long_tail);
    body.push('\n');
    repo.save_chapter("books", &dom.slug, &ch.rel_path, &body)
        .unwrap();

    let mut app = App::new(repo).unwrap();
    app.open_chapter_details("books", &dom.slug, &ch.rel_path, "notes");
    app.focus = copinote::app::Focus::LiveNote;
    // Scroll Live Note all the way down to the last line.
    let last_idx = app.live_note.as_ref().unwrap().lines.len().saturating_sub(1);
    app.live_note.as_mut().unwrap().row = last_idx;
    app.live_note.as_mut().unwrap().col = 0;

    // Small terminal height forces scrolling and wrapping of the last line across multiple rows.
    let backend = TestBackend::new(72, 14);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(
        screen.contains("FINAL_SENTINEL_WORD."),
        "expected full wrapped last line including tail token to be visible, got:\n{screen}"
    );
}

#[test]
fn editing_note_in_focus_mode_stays_in_left_column_and_keeps_pdf_open() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = dir.path().join("alpha.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("books", "Alpha", &pdf_path, 3)
        .unwrap();
    let ch = repo.create_chapter("books", &dom.slug, "notes").unwrap();
    repo.save_chapter("books", &dom.slug, &ch.rel_path, "# Notes\n\nBody\n")
        .unwrap();

    let mut app = App::new(repo).unwrap();
    app.open_chapter_details("books", &dom.slug, &ch.rel_path, "notes");
    app.focus = copinote::app::Focus::LiveNote;
    assert!(app.is_focus_mode());
    assert!(!app.is_editing_in_focus_mode());

    // `/edit` from Live Note keeps PDF open on right and queues external editor.
    copinote::command::handlers::execute_raw(&mut app, "/edit");
    assert!(app.is_focus_mode());
    let req = app
        .pending_external_edit
        .take()
        .expect("expected external edit request from Live Note");
    assert_eq!(req.rel_path, ch.rel_path);
    assert_eq!(req.line, Some(1));
    assert!(matches!(
        app.right_panel,
        copinote::app::RightPanelView::OpenDom { .. }
    ));
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);

    let backend = TestBackend::new(110, 26);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(screen.contains("[NORMAL]"), "expected rendered Live Note:\n{screen}");
    assert!(screen.contains("Alpha"), "expected PDF viewer to remain open on right:\n{screen}");
    assert!(
        screen.contains("Page 1/3"),
        "expected PDF page indicator on right:\n{screen}"
    );

    // Simulate external edit saving to disk -> finish_external_edit refreshes Live Note.
    std::fs::write(&req.path, "# notes\nUpdated via $EDITOR!\n").unwrap();
    app.finish_external_edit(&req);
    assert!(app.is_focus_mode());
    assert!(!app.is_editing_in_focus_mode());
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);
    assert!(app
        .live_note
        .as_ref()
        .unwrap()
        .to_markdown()
        .contains("Updated via $EDITOR!"));
}

#[test]
fn focus_mode_ctrl_f_fuzzy_searches_entire_pdf_and_restores_chapter_save_points() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = dir.path().join("quantum.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("books", "Quantum", &pdf_path, 5)
        .unwrap();
    let ch1 = repo.create_chapter("books", &dom.slug, "Intro").unwrap();
    let ch2 = repo.create_chapter("books", &dom.slug, "Gates").unwrap();
    repo.save_chapter(
        "books",
        &dom.slug,
        &ch1.rel_path,
        "# Intro\nline one\nline two\nline three\n",
    )
    .unwrap();
    repo.save_chapter(
        "books",
        &dom.slug,
        &ch2.rel_path,
        "# Gates\nnotes\nHadamard transform creates superposition\n",
    )
    .unwrap();

    let mut app = App::new(repo.clone()).unwrap();
    app.open_chapter_details("books", &dom.slug, &ch1.rel_path, "Intro");
    // Move PDF to page 4 and Live Note to row 2 in ch1.
    app.pdf_goto_page(4);
    app.focus = copinote::app::Focus::LiveNote;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.live_note.as_ref().unwrap().row, 2);

    // Seed a synthetic PDF page index entry on page 5 to test full-PDF search.
    if let Some(viewer) = app.pdf_viewer.as_mut() {
        viewer.search_index = Some(vec![
            (1, vec!["Preface and overview".to_owned()]),
            (5, vec!["Entanglement Bell State formula".to_owned()]),
        ]);
    }

    // Ctrl-F is removed and no longer triggers search.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.focus_content_search);

    // `ff` from LiveNote opens same-PDF notes fuzzy finder (switching only LiveNote).
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    assert!(app.show_floating_browser);
    assert_eq!(app.focus, copinote::app::Focus::Browser);
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.show_floating_browser);
    assert_eq!(app.focus, copinote::app::Focus::LiveNote);

    // `ff` from PDF pane opens global PDF content search across notes and PDF pages.
    app.focus = copinote::app::Focus::RightPanel;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::FuzzySearch);
    assert!(app.focus_content_search);
    assert_eq!(app.search_return_focus, copinote::app::Focus::RightPanel);

    let mut terminal = Terminal::new(TestBackend::new(100, 22)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("PDF Content Search"));

    // Esc cancels and restores focus to RightPanel.
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.focus_content_search);
    assert_eq!(app.focus, copinote::app::Focus::RightPanel);

    // Fuzzy query "hdmrd" matches ch2's "Hadamard transform..." note line.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for c in "hdmrd".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let note_screen = buffer_text(&terminal);
    assert!(note_screen.contains("Hadamard transform"));
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.live_note.as_ref().map(|n| n.rel_path.as_str()),
        Some(ch2.rel_path.as_str())
    );
    assert_eq!(app.live_note.as_ref().unwrap().row, 2);

    // Verify ch1 save point was persisted to dom.toml before switching to ch2!
    let saved_dom = repo.load_dom("books", &dom.slug).unwrap();
    let sp = saved_dom.save_point(&ch1.rel_path).expect("expected ch1 save point");
    assert_eq!(sp.page, 4);
    assert_eq!(sp.note_row, 2);

    // `ff` from PDF pane matching "bellstate" jumps PDF viewer to page 5.
    app.focus = copinote::app::Focus::RightPanel;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for c in "bellstate".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("p.5"));
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 5);

    // Re-opening ch1 on a fresh App instance restores page 4 and Live Note row 2.
    let mut restarted = App::new(repo).unwrap();
    restarted.open_chapter_in_pdf("books", &dom.slug, &ch1.rel_path, "Intro");
    assert_eq!(restarted.pdf_viewer.as_ref().unwrap().current_page, 4);
    assert_eq!(restarted.live_note.as_ref().unwrap().row, 2);
}

#[test]
fn project_command_inline_hint_tab_switches_and_enter_approves() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project("Beta", "").unwrap();
    let mut app = App::new(repo).unwrap();

    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "project ".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let initial_screen = buffer_text(&terminal);
    // Minimal popup highlights item 1 (`alpha/`) immediately, with zero placeholders.
    assert!(initial_screen.contains("Projects"));
    assert!(initial_screen.contains("> alpha/"));
    assert!(!initial_screen.contains("<name>"));
    assert!(!initial_screen.contains("<parent>/<child>"));
    assert!(!initial_screen.contains("<child>"));

    // Enter immediately (without pressing Tab first) approves highlighted item 1 (`alpha/`).
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Command);
    assert_eq!(app.command_input, "/project alpha/");
    assert_eq!(app.command_hint_idx, None);

    // Clear back to `/project ` and test Tab/Shift-Tab cycling.
    for _ in 0.."alpha/".len() {
        app.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    }
    assert_eq!(app.command_input, "/project ");

    // First Tab advances straight from item 1 (`alpha/`) to item 2 (`beta/`).
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.command_hint_idx, Some(1));
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("> beta/"));

    // Next Tab wraps back to item 1 (`alpha/`).
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.command_hint_idx, Some(0));
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("> alpha/"));

    // Shift-Tab wraps back to item 2 (`beta/`).
    app.handle_key_event(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(app.command_hint_idx, Some(1));

    // Enter approves the highlighted hint candidate (`beta/`) without running command yet.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Command);
    assert_eq!(app.command_input, "/project beta/");
    assert_eq!(app.command_hint_idx, None);

    // Finish typing child name and press Enter to create nested project under beta.
    for c in "Child".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    let created = app.repo().load_project("child").unwrap();
    assert_eq!(created.parent.as_deref(), Some("beta"));

    // Mixed-case / display-name typing shows only the matching name (no `<child>` placeholder).
    app.repo().create_project("SR Quantum", "").unwrap();
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "project SR Q".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let popup_screen = buffer_text(&terminal);
    assert!(popup_screen.contains(" Projects "));
    assert!(popup_screen.contains("sr-quantum/"));
    assert!(popup_screen.contains("-> sr-quantum/"));
    assert!(!popup_screen.contains("<child>"));

    // Tab highlights row 0 and Enter approves `/project sr-quantum/`.
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(app.command_hint_idx, Some(0));
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("> sr-quantum/"));
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.command_input, "/project sr-quantum/");
}

#[test]
fn note_command_suggests_one_level_at_a_time_and_creates_nested_note() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project_under("Sub", "", Some("alpha")).unwrap();
    repo.create_note("alpha", None, "Overview").unwrap();
    repo.create_note("alpha", Some("notes/overview.md"), "Deep").unwrap();

    let mut app = App::new(repo).unwrap();
    app.reload_tree().unwrap();

    // Level 0: `/note ` lists root project `alpha/` only (not `sub/` or `overview/`).
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "note ".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    assert_eq!(app.create_inline_hint_candidates(), vec!["alpha/"]);
    let mut terminal = Terminal::new(TestBackend::new(90, 16)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let s0 = buffer_text(&terminal);
    assert!(s0.contains(" Target "));
    assert!(s0.contains("> alpha/"));
    assert!(!s0.contains("sub/"));

    // Enter confirms level 0 -> `/note alpha/`.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.command_input, "/note alpha/");

    // Level 1: `/note alpha/` lists 1 level: child project `sub/` and top-level note `overview/`.
    let level1 = app.create_inline_hint_candidates();
    assert_eq!(level1, vec!["alpha/sub/", "alpha/overview/"]);

    // Tab selects `alpha/overview/`, Enter confirms.
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.command_input, "/note alpha/overview/");

    // Level 2: `/note alpha/overview/` lists child note `deep/`.
    assert_eq!(
        app.create_inline_hint_candidates(),
        vec!["alpha/overview/deep/"]
    );

    // Type new leaf title and press Enter to create nested note under `notes/overview.md`.
    for c in "Summary".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app
        .repo()
        .note_path("alpha", "notes/overview/summary.md")
        .exists());
}

#[test]
fn focus_mode_ctrl_f_n_and_shift_n_iterate_matches() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = dir.path().join("waves.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("books", "Waves", &pdf_path, 5)
        .unwrap();
    let ch = repo.create_chapter("books", &dom.slug, "Main").unwrap();

    let mut app = App::new(repo).unwrap();
    app.open_chapter_in_pdf("books", &dom.slug, &ch.rel_path, "main");
    if let Some(viewer) = app.pdf_viewer.as_mut() {
        viewer.search_index = Some(vec![
            (2, vec!["photon energy formula".to_owned()]),
            (4, vec!["photon momentum vector".to_owned()]),
        ]);
    }
    app.focus = copinote::app::Focus::RightPanel;
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    for c in "photon".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);

    // `n` jumps to next match (page 4), next `n` wraps to page 2, `N` steps back to page 4.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 4);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 2);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT));
    assert_eq!(app.pdf_viewer.as_ref().unwrap().current_page, 4);
}

#[test]
fn live_note_renders_styled_markdown_and_update_notice_popup_dismisses() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Books", "").unwrap();
    let pdf_path = dir.path().join("md.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo.create_dom_from_pdf("books", "Md", &pdf_path, 2).unwrap();
    let ch = repo.create_chapter("books", &dom.slug, "Main").unwrap();
    repo.save_chapter(
        "books",
        &dom.slug,
        &ch.rel_path,
        "# Heading\n> quoted text\n- bullet **bold** `code`\n",
    )
    .unwrap();

    let mut app = App::new(repo).unwrap();
    app.open_chapter_details("books", &dom.slug, &ch.rel_path, "main");
    app.update_notice = Some(copinote::update::UpdateNotice {
        behind_count: 2,
        latest_commit: "abc1234 polish ui".to_owned(),
    });

    let mut terminal = Terminal::new(TestBackend::new(110, 20)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let screen = buffer_text(&terminal);

    // Rendered Markdown strips raw delimiters and renders clean markers.
    assert!(screen.contains("Heading"));
    assert!(!screen.contains("# Heading"));
    assert!(screen.contains("│ quoted text"));
    assert!(screen.contains("• bullet bold code"));
    assert!(!screen.contains("**bold**"));
    assert!(!screen.contains("`code`"));

    // Update notification popup is visible until dismissed by Esc.
    assert!(screen.contains("Update Available"));
    assert!(screen.contains("2 new commits"));
    assert!(screen.contains("copinote update"));

    app.focus = copinote::app::Focus::LiveNote;
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.update_notice_dismissed);
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(!buffer_text(&terminal).contains("Update Available"));
}

#[test]
fn pdf_and_note_commands_suggest_one_level_projects_and_pdfs() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project_under("Sub", "", Some("alpha")).unwrap();
    repo.create_project("Beta", "").unwrap();
    let pdf_path = dir.path().join("guide.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    repo.create_dom_from_pdf("alpha", "Guide", &pdf_path, 3)
        .unwrap();

    let mut app = App::new(repo).unwrap();
    app.reload_tree().unwrap();

    // `/pdf ` suggests root projects 1 level at a time (`alpha/`, `beta/`), Tab cycles, Enter confirms.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "pdf ".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    assert_eq!(app.create_inline_hint_candidates(), vec!["alpha/", "beta/"]);
    let mut terminal = Terminal::new(TestBackend::new(90, 16)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let pdf_popup = buffer_text(&terminal);
    assert!(pdf_popup.contains(" Projects "));
    assert!(pdf_popup.contains("> alpha/"));
    assert!(!pdf_popup.contains("sub/"));

    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.command_input, "/pdf alpha/");
    assert_eq!(app.create_inline_hint_candidates(), vec!["alpha/sub/"]);

    // Escape and test `/note alpha/` includes PDF `guide/` alongside child project `sub/`.
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "note alpha/".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    assert_eq!(
        app.create_inline_hint_candidates(),
        vec!["alpha/sub/", "alpha/guide/"]
    );
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    assert!(buffer_text(&terminal).contains("guide/"));

    // Select `alpha/guide/` via Tab + Enter -> inside PDF, no deeper suggestions.
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.command_input, "/note alpha/guide/");
    assert!(app.create_inline_hint_candidates().is_empty());

    // Type note title and press Enter to attach note under PDF `guide`.
    for c in "KeyTakeaways".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app
        .repo()
        .chapter_path("alpha", "guide", "chapters/keytakeaways.md")
        .exists());
}

#[test]
fn browser_normal_and_visual_copy_paste_and_placement_prompt() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    repo.create_project("Alpha", "").unwrap();
    repo.create_project("Beta", "").unwrap();
    let n1 = repo.create_note("alpha", None, "First").unwrap();
    repo.save_note("alpha", &n1.rel_path, "# First\nhello\n")
        .unwrap();
    let n2 = repo.create_note("beta", None, "Target").unwrap();
    repo.save_note("beta", &n2.rel_path, "# Target\nworld\n")
        .unwrap();

    let pdf_path = dir.path().join("guide.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = repo
        .create_dom_from_pdf("alpha", "Guide", &pdf_path, 2)
        .unwrap();
    repo.create_structured_chapter_at_rel("alpha", &dom.slug, "chapters/intro.md", "Intro", 1, &[])
        .unwrap();

    let mut app = App::new(repo).unwrap();
    app.expand_project("alpha");
    app.expand_project("beta");
    app.reload_tree().unwrap();

    // 1. Normal mode `yy` on PDF -> `p` on target Note pastes PDF into Note's parent project (`beta`).
    app.select_pdf("alpha", "guide");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(app.pending_y);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(!app.pending_y);
    assert_eq!(app.browser_clipboard.len(), 1);

    app.select_note("beta", &n2.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.repo().load_dom("beta", "guide").is_ok());
    assert!(app
        .repo()
        .chapter_path("beta", "guide", "chapters/intro.md")
        .exists());

    // 2. Normal mode `yy` on Note -> `p` on another Note opens ConfirmPaste prompt.
    app.select_note("alpha", &n1.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

    app.select_note("beta", &n2.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmPaste);

    let mut terminal = Terminal::new(TestBackend::new(100, 18)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let prompt_screen = buffer_text(&terminal);
    assert!(prompt_screen.contains("PASTE"), "expected PASTE badge:\n{prompt_screen}");
    assert!(prompt_screen.contains("same-level"), "expected prompt text:\n{prompt_screen}");

    // Choose `s` (same-level) -> creates `notes/first.md` under `beta`.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.repo().note_path("beta", "notes/first.md").exists());

    // Paste again onto `notes/target.md` and choose `n` (nested) -> creates `notes/target/first.md`.
    app.select_note("beta", &n2.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmPaste);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app
        .repo()
        .note_path("beta", "notes/target/first.md")
        .exists());

    // Paste again and cancel with Esc -> no new file created.
    app.select_note("beta", &n2.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmPaste);
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.repo().note_path("beta", "notes/first-2.md").exists());

    // 3. Normal mode `yy` on Project -> `p` on Project prompts same-level vs nested.
    app.select_project("alpha");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    app.select_project("beta");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::ConfirmPaste);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    let nested_children = app.repo().list_child_projects(Some("beta")).unwrap();
    assert_eq!(nested_children.len(), 1);
    assert_eq!(nested_children[0].slug, "alpha-2");

    // 4. Visual mode `v` -> `y` yanks range (deduplicating nested descendants) and `p` pastes.
    app.select_note("beta", &n2.rel_path);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Visual);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    // `notes/target.md` is ancestor of `notes/target/first.md`, so dedup leaves 1 clipboard item.
    assert_eq!(app.browser_clipboard.len(), 1);

    // Visual `p` onto `alpha` project exits Visual mode and pastes the note tree directly.
    app.select_project("alpha");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Visual);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.repo().note_path("alpha", "notes/target.md").exists());
    assert!(app
        .repo()
        .note_path("alpha", "notes/target/first.md")
        .exists());
}
