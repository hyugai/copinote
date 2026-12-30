use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use copinote::app::{App, Focus, Mode, RightPanelView};
use copinote::command::handlers::execute_raw;
use copinote::command::{Command, CommandError, parse_command, suggest_commands};
use copinote::config::Config;
use copinote::editor::RightEditor;
use copinote::pdf::{PageBBoxes, PdfBackend, PdfResult};
use copinote::picker::{FilePicker, PickOutcome};
use copinote::storage::Repository;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::{DynamicImage, Rgba, RgbaImage};
use tempfile::TempDir;

struct MockPicker(PickOutcome);

impl FilePicker for MockPicker {
    fn pick_pdf(&self, _start_dir: &Path) -> Result<PickOutcome, String> {
        Ok(self.0.clone())
    }
}

struct StubPdfBackend;

impl PdfBackend for StubPdfBackend {
    fn page_count(&self, _pdf_path: &Path) -> PdfResult<usize> {
        Ok(2)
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
            64,
            64,
            Rgba([255, 255, 255, 255]),
        ));
        img.save(out_png).unwrap();
        Ok(out_png.to_path_buf())
    }

    fn extract_bboxes(&self, _pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
        Ok(Vec::new())
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn type_command(app: &mut App, cmd: &str) {
    app.handle_key_event(key(KeyCode::Char('/')));
    for ch in cmd.chars() {
        app.handle_key_event(key(KeyCode::Char(ch)));
    }
    app.handle_key_event(key(KeyCode::Enter));
}

fn setup_app() -> (TempDir, App) {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let app = App::new(repo).unwrap();
    (dir, app)
}

#[test]
fn parses_valid_and_invalid_commands() {
    assert_eq!(
        parse_command("/project Distributed Systems").unwrap(),
        Command::Project {
            name: "Distributed Systems".into()
        }
    );
    assert_eq!(parse_command("open").unwrap(), Command::Open { path: None });
    assert_eq!(parse_command("details").unwrap(), Command::Details);
    assert!(matches!(
        parse_command("/details extra"),
        Err(CommandError::UnexpectedArg { command: "details", .. })
    ));
    assert_eq!(parse_command("/pdf").unwrap(), Command::Pdf { start_dir: None });
    assert_eq!(
        parse_command("/pdf /tmp/papers").unwrap(),
        Command::Pdf {
            start_dir: Some("/tmp/papers".into())
        }
    );
    assert_eq!(
        parse_command("/open ./docs/raft.pdf").unwrap(),
        Command::Open {
            path: Some("./docs/raft.pdf".into())
        }
    );
    assert_eq!(parse_command("/edit").unwrap(), Command::Edit);
    assert_eq!(
        parse_command("/chapter Leader Election").unwrap(),
        Command::Chapter {
            title: "Leader Election".into()
        }
    );
    assert_eq!(parse_command("/refresh").unwrap(), Command::Refresh);
    assert!(matches!(
        parse_command("/refresh extra"),
        Err(CommandError::UnexpectedArg { command: "refresh", .. })
    ));
    assert!(suggest_commands("/ref").iter().any(|(u, _)| *u == "refresh"));
    assert_eq!(parse_command("/del").unwrap(), Command::Del);
    assert_eq!(parse_command("/w"), Err(CommandError::Unknown("w".into())));
    assert_eq!(parse_command("/q"), Err(CommandError::Unknown("q".into())));
    assert_eq!(parse_command("/help").unwrap(), Command::Help);

    assert_eq!(parse_command("   "), Err(CommandError::Empty));
    assert!(matches!(
        parse_command("/project"),
        Err(CommandError::MissingArg { command: "project", .. })
    ));
    assert!(matches!(
        parse_command("/chapter"),
        Err(CommandError::MissingArg { command: "chapter", .. })
    ));
    assert!(matches!(
        parse_command("/del extra"),
        Err(CommandError::UnexpectedArg { command: "del", .. })
    ));
    assert!(matches!(
        parse_command("/nope"),
        Err(CommandError::Unknown(_))
    ));
}

#[test]
fn command_mode_project_chapter_edit_del_and_quit() {
    let (dir, mut app) = setup_app();

    // Create project via / command mode.
    type_command(&mut app, "project Systems");
    assert_eq!(app.nodes.len(), 1);
    assert_eq!(app.command_history, vec!["/project Systems".to_owned()]);

    // `/edit` is restricted to notes and PDFs (rejects Project).
    execute_raw(&mut app, "/edit");
    assert!(app.active_editor.is_none());
    assert_eq!(app.focus, Focus::Browser);

    // Create a note and verify /edit queues external editor (`$EDITOR`).
    execute_raw(&mut app, "/note Scratch");
    execute_raw(&mut app, "/edit");
    let req = app
        .pending_external_edit
        .take()
        .expect("expected external edit request for note");
    assert!(req.path.ends_with("notes/scratch.md"));
    assert!(app.active_editor.is_none());
    assert_eq!(app.focus, Focus::Browser);

    // Create DOM and add chapter via /chapter.
    let pdf_path = dir.path().join("raft.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 content").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("systems", "Raft", &pdf_path, 12)
        .unwrap();
    app.expand_project("systems");
    app.reload_tree().unwrap();
    app.select_pdf("systems", &dom.slug);

    type_command(&mut app, "chapter Overview");
    let reloaded = app.repo().load_dom("systems", &dom.slug).unwrap();
    assert_eq!(reloaded.chapters, vec!["chapters/overview.md".to_owned()]);

    // /del opens confirm modal; 'n' cancels.
    type_command(&mut app, "del");
    assert_eq!(app.mode, Mode::ConfirmDelete);
    app.handle_key_event(key(KeyCode::Char('n')));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.repo().load_dom("systems", &dom.slug).is_ok());

    // /del + 'y' deletes selected chapter.
    type_command(&mut app, "del");
    app.handle_key_event(key(KeyCode::Char('y')));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app
        .repo()
        .load_dom("systems", &dom.slug)
        .unwrap()
        .chapters
        .is_empty());

    // /help toggles help overlay.
    type_command(&mut app, "help");
    assert_eq!(app.mode, Mode::Help);
    app.handle_key_event(key(KeyCode::Esc));
    assert_eq!(app.mode, Mode::Normal);

    // Normal-mode q exits (instead of /q).
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(app.should_quit);
}

#[test]
fn command_history_recall_with_up_and_down() {
    let (_dir, mut app) = setup_app();
    type_command(&mut app, "project Alpha");
    type_command(&mut app, "project Beta");

    app.handle_key_event(key(KeyCode::Char('/')));
    app.handle_key_event(key(KeyCode::Up));
    assert_eq!(app.command_input, "/project Beta");
    app.handle_key_event(key(KeyCode::Up));
    assert_eq!(app.command_input, "/project Alpha");
    app.handle_key_event(key(KeyCode::Down));
    assert_eq!(app.command_input, "/project Beta");
    app.handle_key_event(key(KeyCode::Down));
    assert!(app.command_input.is_empty());
}

#[test]
fn command_suggestions_and_tab_completion() {
    let (_dir, mut app) = setup_app();
    let matches = suggest_commands("/pr");
    assert_eq!(matches.len(), 1);
    assert!(matches[0].0.starts_with("project"));

    app.handle_key_event(key(KeyCode::Char('/')));
    app.handle_key_event(key(KeyCode::Char('p')));
    app.handle_key_event(key(KeyCode::Char('r')));
    app.handle_key_event(key(KeyCode::Tab));
    assert_eq!(app.command_input, "/project ");
}

#[test]
fn pdf_command_external_picker_outcomes() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let mut app = App::with_pdf_backend(repo, Arc::new(StubPdfBackend)).unwrap();

    let pdf_path = dir.path().join("picked.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 picked").unwrap();

    // Without a project, /pdf warns instead of opening picker.
    app.set_file_picker(Arc::new(MockPicker(PickOutcome::Selected(pdf_path.clone()))));
    execute_raw(&mut app, "/pdf");
    assert!(app.pdf_viewer.is_none());

    // With a project, Selected imports PDF into a DOM WITHOUT opening the right panel.
    execute_raw(&mut app, "/project Inbox");
    execute_raw(&mut app, &format!("/pdf {}", dir.path().display()));
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    assert_eq!(app.repo().list_doms("inbox").unwrap().len(), 1);
    assert!(matches!(app.selected_entity(), Some(copinote::app::EntityRef::Pdf { .. })));

    // Pressing l or Enter on PDF does NOT open the right panel.
    app.handle_key_event(key(KeyCode::Enter));
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    app.handle_key_event(key(KeyCode::Char('l')));
    assert_eq!(app.right_panel, RightPanelView::Hidden);

    // /edit on unopened PDF opens the PDF directly (into annotate mode or scanned notice).
    execute_raw(&mut app, "/edit");
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert!(app.active_editor.is_none());
    app.force_close_right_panel();
    assert_eq!(app.right_panel, RightPanelView::Hidden);

    // /open on selected Project is rejected; /open on selected PDF opens right panel
    // while leaving left panel as Browser.
    app.select_project("inbox");
    execute_raw(&mut app, "/open");
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    app.select_pdf("inbox", "picked");
    execute_raw(&mut app, "/open");
    assert!(matches!(app.right_panel, RightPanelView::OpenDom { .. }));
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);

    // /details on selected PDF is rejected (notes only).
    execute_raw(&mut app, "/details");
    assert_eq!(
        app.status.as_ref().map(|s| s.level),
        Some(copinote::app::StatusLevel::Error)
    );
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);

    // Cancelled leaves state intact.
    app.set_file_picker(Arc::new(MockPicker(PickOutcome::Cancelled)));
    execute_raw(&mut app, "/pdf");
    assert!(app.status.as_ref().unwrap().text.contains("cancelled"));

    // External browser fallback gives guidance to run /open.
    app.set_file_picker(Arc::new(MockPicker(PickOutcome::OpenedExternalBrowser {
        tool: "dolphin",
        dir: dir.path().to_path_buf(),
    })));
    execute_raw(&mut app, "/pdf");
    assert!(app.status.as_ref().unwrap().text.contains("/open"));

    // Unavailable reports helpful error.
    app.set_file_picker(Arc::new(MockPicker(PickOutcome::Unavailable)));
    execute_raw(&mut app, "/pdf");
    assert!(app.status.as_ref().unwrap().text.contains("No external file explorer"));
}

#[test]
fn dirty_editor_prompts_before_quit() {
    let (_dir, mut app) = setup_app();
    execute_raw(&mut app, "/project Notes");
    execute_raw(&mut app, "/note Scratch");
    let content = app.repo().load_note("notes", "notes/scratch.md").unwrap();
    let mut ed = copinote::editor::ChapterEditor::new(
        "notes".to_owned(),
        String::new(),
        "notes/scratch.md".to_owned(),
        &content,
    );
    ed.insert_char('!');
    app.active_editor = Some(RightEditor::Note(ed));
    app.right_panel = RightPanelView::Edit;
    assert!(app.is_dirty());

    // Return focus to Browser, then Normal-mode q prompts before quit.
    app.focus = Focus::Browser;
    app.handle_key_event(key(KeyCode::Char('q')));
    assert_eq!(app.mode, Mode::ConfirmQuit);
    assert!(!app.should_quit);

    // Cancel keeps app running.
    app.handle_key_event(key(KeyCode::Esc));
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.should_quit);

    // Save & quit persists change and exits.
    app.handle_key_event(key(KeyCode::Char('q')));
    app.handle_key_event(key(KeyCode::Char('s')));
    assert!(app.should_quit);
    assert!(app
        .repo()
        .load_note("notes", "notes/scratch.md")
        .unwrap()
        .contains('!'));
}

#[test]
fn ex_commands_w_q_qbang_and_wq() {
    let (_dir, mut app) = setup_app();
    execute_raw(&mut app, "/project Alpha");
    execute_raw(&mut app, "/note Draft");
    let content = app.repo().load_note("alpha", "notes/draft.md").unwrap();
    let mut ed = copinote::editor::ChapterEditor::new(
        "alpha".to_owned(),
        String::new(),
        "notes/draft.md".to_owned(),
        &content,
    );
    ed.insert_char('!');
    app.active_editor = Some(RightEditor::Note(ed));
    app.right_panel = RightPanelView::Edit;
    assert!(app.is_dirty());

    // :q refuses while dirty.
    execute_raw(&mut app, ":q");
    assert!(app.has_right_panel());
    assert!(app.status.as_ref().unwrap().text.contains("add !"));

    // :q! discards and closes editor.
    execute_raw(&mut app, ":q!");
    assert!(!app.has_right_panel());
    assert!(!app
        .repo()
        .load_note("alpha", "notes/draft.md")
        .unwrap()
        .contains('!'));

    // :wq saves and closes editor.
    let mut ed2 = copinote::editor::ChapterEditor::new(
        "alpha".to_owned(),
        String::new(),
        "notes/draft.md".to_owned(),
        &content,
    );
    ed2.insert_char('?');
    app.active_editor = Some(RightEditor::Note(ed2));
    app.right_panel = RightPanelView::Edit;
    app.focus = Focus::RightPanel;
    execute_raw(&mut app, ":wq");
    assert!(!app.has_right_panel());
    assert!(app
        .repo()
        .load_note("alpha", "notes/draft.md")
        .unwrap()
        .contains('?'));

    // With no active editor, :q / :q! / :wq and Ctrl+C do not exit the app.
    for cmd in [":q", ":q!", ":wq"] {
        execute_raw(&mut app, cmd);
        assert!(!app.should_quit);
        assert_eq!(app.status.as_ref().unwrap().text, "q: exit");
    }
    app.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!app.should_quit);

    // Visual mode q does not exit either.
    app.handle_key_event(key(KeyCode::Char('v')));
    assert_eq!(app.mode, Mode::Visual);
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(!app.should_quit);
    app.handle_key_event(key(KeyCode::Esc));

    // Only Normal-mode q exits (when not in Focus Mode).
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(app.should_quit);
}

#[test]
fn q_exits_focus_mode_first_and_only_exits_app_from_browser_normal() {
    let (dir, mut app) = setup_app();
    execute_raw(&mut app, "/project Study");
    let pdf_path = dir.path().join("book.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("study", "Book", &pdf_path, 2)
        .unwrap();
    let ch = app.repo().create_chapter("study", &dom.slug, "One").unwrap();
    app.expand_dom("study", &dom.slug);
    app.reload_tree().unwrap();

    // 1) In right-panel PDF viewer: `Esc` or `q` closes the right PDF panel (not app).
    app.open_chapter_in_pdf("study", &dom.slug, &ch.rel_path, "One");
    app.focus = Focus::RightPanel;
    assert!(app.has_open_pdf());
    app.handle_key_event(key(KeyCode::Esc));
    assert!(!app.should_quit);
    assert!(!app.has_open_pdf());

    // 2) With left-panel Live Note open: `q` closes left note back to Browser (not app).
    app.open_chapter_details("study", &dom.slug, &ch.rel_path, "One");
    app.focus = Focus::LiveNote;
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(!app.should_quit);
    assert_eq!(app.left_panel, copinote::app::LeftPanelView::Browser);
    assert_eq!(app.focus, Focus::Browser);
    // Right PDF stays open independently; closing it returns cleanly to Browser.
    assert!(app.has_open_pdf());
    app.close_right_panel();

    // 3) In PDF annotate/insert mode: `q` is ignored (does not exit annotate or app).
    app.open_chapter_details("study", &dom.slug, &ch.rel_path, "One");
    app.pdf_viewer.as_mut().unwrap().annotate.active = true;
    app.focus = Focus::RightPanel;
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(!app.should_quit);
    assert!(app.has_open_pdf());
    app.pdf_viewer.as_mut().unwrap().annotate.active = false;
    app.close_right_panel();
    app.close_left_note_panel();

    // 4) In Browser Normal mode: `q` exits the app.
    assert_eq!(app.focus, Focus::Browser);
    assert!(!app.has_open_pdf());
    app.handle_key_event(key(KeyCode::Char('q')));
    assert!(app.should_quit);
}

#[test]
fn exiting_note_or_chapter_edit_restores_last_opened_chapter_or_attached_pdf() {
    let (_dir, mut app) = setup_app();
    execute_raw(&mut app, "/project Study");
    let pdf_path = _dir.path().join("book.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("study", "Book", &pdf_path, 3)
        .unwrap();
    let ch1 = app.repo().create_chapter("study", &dom.slug, "One").unwrap();
    let ch2 = app.repo().create_chapter("study", &dom.slug, "Two").unwrap();
    execute_raw(&mut app, "/note Scratch");
    app.expand_project("study");
    app.expand_dom("study", &dom.slug);
    app.reload_tree().unwrap();

    // Case 1: Editing a standalone note from Browser queues external editor and stays in Browser.
    app.select_note("study", "notes/scratch.md");
    execute_raw(&mut app, "/edit");
    let req = app.pending_external_edit.take().expect("external edit for note");
    assert!(req.path.ends_with("notes/scratch.md"));
    app.finish_external_edit(&req);
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    assert_eq!(app.focus, Focus::Browser);

    // Case 2: Editing a chapter note from Browser queues external editor and returns to Browser.
    app.select_chapter("study", &dom.slug, &ch2.rel_path);
    execute_raw(&mut app, "/edit");
    let req = app.pending_external_edit.take().expect("external edit for chapter");
    assert!(req.path.ends_with(&ch2.rel_path));
    std::fs::write(&req.path, "# Two\n!\n").unwrap();
    app.finish_external_edit(&req);
    assert_eq!(app.right_panel, RightPanelView::Hidden);
    assert_eq!(app.focus, Focus::Browser);
    assert!(app
        .repo()
        .load_chapter("study", &dom.slug, &ch2.rel_path)
        .unwrap()
        .contains('!'));

    // Case 3: Editing a note from left-panel Live Note queues external editor with line hint and reloads.
    app.repo()
        .save_chapter("study", &dom.slug, &ch1.rel_path, "# One\n\nLine 2\n")
        .unwrap();
    app.open_chapter_details("study", &dom.slug, &ch1.rel_path, "One");
    app.focus = Focus::LiveNote;
    app.handle_key_event(key(KeyCode::Char('j')));
    execute_raw(&mut app, "/edit");
    let req = app.pending_external_edit.take().expect("external edit from Live Note");
    assert_eq!(req.line, Some(2));
    std::fs::write(&req.path, "# One\n\nUpdated Line 2\n").unwrap();
    app.finish_external_edit(&req);
    assert!(matches!(
        &app.right_panel,
        RightPanelView::OpenDom {
            project_slug,
            dom_slug,
        } if project_slug == "study" && dom_slug == &dom.slug
    ));
    assert_eq!(
        app.live_note.as_ref().map(|n| n.rel_path.as_str()),
        Some(ch1.rel_path.as_str())
    );
    assert!(app
        .live_note
        .as_ref()
        .unwrap()
        .to_markdown()
        .contains("Updated Line 2"));
    assert_eq!(app.focus, Focus::LiveNote);
    assert!(!app.is_editing_in_focus_mode());
    let browser_cursor_before = app.cursor;
    app.handle_key_event(key(KeyCode::Char('j')));
    assert_eq!(app.cursor, browser_cursor_before);
    assert_eq!(app.live_note.as_ref().unwrap().row, 2);
}

#[test]
fn update_helpers_resolve_paths_install_atomically_and_reject_dirty_repo() {
    use copinote::update::{
        check_clean_working_tree, install_binary_atomic, resolve_install_path, resolve_repo_dir,
    };
    use std::path::Path;
    use std::process::Command;

    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();

    // Missing Cargo.toml fails clearly.
    let err = resolve_repo_dir(Some(repo_dir.to_str().unwrap())).unwrap_err();
    assert!(err.contains("Cargo.toml"));

    // Missing .git fails clearly.
    std::fs::write(repo_dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    let err = resolve_repo_dir(Some(repo_dir.to_str().unwrap())).unwrap_err();
    assert!(err.contains(".git"));

    // Initialize real git repo, verify clean passes and dirty stops with message.
    let init = Command::new("git")
        .args(["init", "-q"])
        .arg(&repo_dir)
        .status()
        .unwrap();
    assert!(init.success());
    let resolved = resolve_repo_dir(Some(repo_dir.to_str().unwrap())).unwrap();
    assert_eq!(resolved, repo_dir);

    // Untracked Cargo.toml makes working tree dirty.
    let err = check_clean_working_tree(&repo_dir).unwrap_err();
    assert!(err.contains("uncommitted changes"));

    Command::new("git")
        .arg("-C")
        .arg(&repo_dir)
        .args(["add", "Cargo.toml"])
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo_dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "init",
        ])
        .status()
        .unwrap();
    check_clean_working_tree(&repo_dir).unwrap();

    // Install path keeps installed binary path, redirects target/* to ~/.local/bin/copinote.
    let installed = resolve_install_path(
        Some(Path::new("/home/u/.local/bin/copinote")),
        Some("/home/u"),
    )
    .unwrap();
    assert_eq!(installed, Path::new("/home/u/.local/bin/copinote"));

    let from_target = resolve_install_path(
        Some(Path::new("/repo/target/release/copinote")),
        Some("/home/u"),
    )
    .unwrap();
    assert_eq!(from_target, Path::new("/home/u/.local/bin/copinote"));

    // Atomic install writes executable binary and leaves no temp files behind.
    let src = tmp.path().join("new-bin");
    let dest_dir = tmp.path().join("bin");
    let dest = dest_dir.join("copinote");
    std::fs::write(&src, b"new-binary").unwrap();
    install_binary_atomic(&src, &dest).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new-binary");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }

    let entries: Vec<_> = std::fs::read_dir(&dest_dir)
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(entries.len(), 1);
}

#[test]
fn project_command_supports_root_and_nested_paths_and_rejects_invalid_paths() {
    let (_dir, mut app) = setup_app();

    execute_raw(&mut app, "/project Research");
    execute_raw(&mut app, "/project research/Quantum");
    execute_raw(&mut app, "/project research/quantum/Gates");
    execute_raw(&mut app, "/project TopLevel");

    let research = app.repo().load_project("research").unwrap();
    let quantum = app.repo().load_project("quantum").unwrap();
    let gates = app.repo().load_project("gates").unwrap();
    let top = app.repo().load_project("toplevel").unwrap();

    assert!(research.parent.is_none());
    assert_eq!(quantum.parent.as_deref(), Some("research"));
    assert_eq!(gates.parent.as_deref(), Some("quantum"));
    assert!(top.parent.is_none());

    // Invalid paths report error without creating projects.
    for bad in ["/project a/", "/project /a", "/project missing/child", "/project quantum/bad"] {
        execute_raw(&mut app, bad);
        assert_eq!(
            app.status.as_ref().map(|s| s.level),
            Some(copinote::app::StatusLevel::Error),
            "expected error for {bad}"
        );
    }
    assert_eq!(app.repo().list_projects().unwrap().len(), 4);
}

#[test]
fn note_command_creates_notes_for_selected_pdf_chapter_and_pdf_path() {
    let (dir, mut app) = setup_app();
    execute_raw(&mut app, "/project Study");
    let pdf_path = dir.path().join("optics.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let dom = app
        .repo()
        .create_dom_from_pdf("study", "Optics", &pdf_path, 4)
        .unwrap();
    app.expand_project("study");
    app.reload_tree().unwrap();
    app.select_pdf("study", &dom.slug);

    // Title-only `/note` with PDF selected creates `chapters/summary.md` under that PDF.
    execute_raw(&mut app, "/note Summary");
    assert!(app
        .repo()
        .chapter_path("study", &dom.slug, "chapters/summary.md")
        .exists());
    let loaded = app.repo().load_dom("study", &dom.slug).unwrap();
    assert_eq!(loaded.chapters, vec!["chapters/summary.md"]);

    // Duplicate note title under the same PDF returns an error instead of overwriting.
    execute_raw(&mut app, "/note Summary");
    assert_eq!(
        app.status.as_ref().map(|s| s.level),
        Some(copinote::app::StatusLevel::Error)
    );

    // With a chapter selected, title-only `/note` creates a sibling note under the same PDF.
    app.select_chapter("study", &dom.slug, "chapters/summary.md");
    execute_raw(&mut app, "/note Formulas");
    assert!(app
        .repo()
        .chapter_path("study", &dom.slug, "chapters/formulas.md")
        .exists());

    // Slash path `/note <project>/<pdf>/<title>` works even when another project is selected.
    execute_raw(&mut app, "/project Other");
    execute_raw(&mut app, "/note study/optics/Exercises");
    assert!(app
        .repo()
        .chapter_path("study", &dom.slug, "chapters/exercises.md")
        .exists());
    assert_eq!(
        app.repo().load_dom("study", &dom.slug).unwrap().chapters.len(),
        3
    );

    // Cannot nest further beneath a PDF segment.
    execute_raw(&mut app, "/note study/optics/extra/Nested");
    assert_eq!(
        app.status.as_ref().map(|s| s.level),
        Some(copinote::app::StatusLevel::Error)
    );
}

#[test]
fn pdf_command_accepts_target_project_path() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("quantum.pdf");
    fs::write(&pdf_path, b"%PDF-1.4 stub").unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path().join("repo"))).unwrap();
    let mut app = App::with_pdf_backend(repo, Arc::new(StubPdfBackend)).unwrap();
    app.set_file_picker(Arc::new(MockPicker(PickOutcome::Selected(pdf_path))));

    execute_raw(&mut app, "/project Research");
    execute_raw(&mut app, "/project research/Physics");
    execute_raw(&mut app, "/project Other");
    assert_eq!(app.active_project_slug().as_deref(), Some("other"));

    // `/pdf research/physics/` imports into `physics` despite `other` being selected.
    execute_raw(&mut app, "/pdf research/physics/");
    assert_eq!(app.repo().list_doms("physics").unwrap().len(), 1);
    assert!(app.repo().list_doms("other").unwrap().is_empty());
}
