use copinote::app::App;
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
fn renders_split_layout_and_left_indented_highlighted_current_line() {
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
    assert!(screen.contains("Browser"));
    assert!(screen.contains("Live Preview"));
    assert!(screen.contains("Alpha"));
    assert!(screen.contains("Beta"));
    assert!(screen.contains("Gamma"));
    assert!(screen.contains("NORMAL | Browser"));

    let buf = terminal.backend().buffer();
    // Inside Browser block (border is at x=0, y=0): inner rows start at x=1, y=1.
    // Row 0 (y=1): relative "  1 " -> digit '1' at x=3.
    // Row 1 (y=2): current "2   " -> digit '2' left-indented at x=1 and highlighted yellow+bold.
    // Row 2 (y=3): relative "  1 " -> digit '1' at x=3.
    assert_eq!(buf[(1, 1)].symbol(), " ");
    assert_eq!(buf[(3, 1)].symbol(), "1");

    let cur_cell = &buf[(1, 2)];
    assert_eq!(cur_cell.symbol(), "2");
    assert_eq!(cur_cell.fg, Color::Yellow);
    assert!(cur_cell.modifier.contains(Modifier::BOLD));

    assert_eq!(buf[(1, 3)].symbol(), " ");
    assert_eq!(buf[(3, 3)].symbol(), "1");
}

#[test]
fn renders_command_mode_bottom_input_box() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let mut app = App::new(repo).unwrap();

    app.handle_key_event(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for ch in "project Notes".chars() {
        app.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();

    let buf = terminal.backend().buffer();
    let bottom_row: String = (0..buf.area.width)
        .map(|x| buf[(x, buf.area.height - 1)].symbol())
        .collect();
    assert!(bottom_row.starts_with("/project Notes"));

    let screen = buffer_text(&terminal);
    assert!(screen.contains("Commands (Tab to complete)"));
}

#[test]
fn renders_chapter_editor_gutter_and_quit_confirm() {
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
    app.select_chapter("notes", &dom.slug, "chapters/01-intro.md");
    app.edit_selected_entity();
    app.handle_key_event(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.request_quit();

    let backend = TestBackend::new(110, 26);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();

    let screen = buffer_text(&terminal);
    assert!(screen.contains("EDIT [Chapter: chapters/01-intro.md | NORMAL] *"));
    assert!(screen.contains("Unsaved Changes"));
}
