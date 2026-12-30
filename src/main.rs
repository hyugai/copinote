use std::env;
use std::io;
use std::panic;
use std::process::Command;
use std::time::{Duration, Instant};

use crossterm::cursor::SetCursorStyle;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::{Picker, ProtocolType};

use copinote::app::{
    App, ExternalEditRequest, Focus, Mode, RightPanelView, StatusLevel, parse_font_size,
    parse_image_protocol,
};
use copinote::config::Config;
use copinote::editor::RightEditor;
use copinote::storage::Repository;
use copinote::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CursorShape {
    Default,
    Block,
    Bar,
}

impl CursorShape {
    fn to_crossterm(self) -> SetCursorStyle {
        match self {
            CursorShape::Default => SetCursorStyle::DefaultUserShape,
            CursorShape::Block => SetCursorStyle::SteadyBlock,
            CursorShape::Bar => SetCursorStyle::SteadyBar,
        }
    }
}

fn desired_cursor_shape(app: &App) -> CursorShape {
    match app.mode {
        Mode::Command | Mode::FuzzySearch => CursorShape::Bar,
        Mode::Visual | Mode::VisualBlock => CursorShape::Block,
        Mode::Normal if app.show_floating_browser && app.focus == Focus::Browser => {
            CursorShape::Bar
        }
        Mode::Normal if app.focus == Focus::RightPanel && app.pty_editor.is_some() => {
            CursorShape::Block
        }
        Mode::Normal if app.focus == Focus::LiveNote && app.is_editing_in_focus_mode() => {
            match &app.active_editor {
                Some(RightEditor::Chapter(ch)) | Some(RightEditor::Note(ch)) if ch.insert_mode => {
                    CursorShape::Bar
                }
                Some(RightEditor::Chapter(_)) | Some(RightEditor::Note(_)) => CursorShape::Block,
                _ => CursorShape::Default,
            }
        }
        Mode::Normal if app.focus == Focus::LiveNote => CursorShape::Default,
        Mode::Normal
            if app.focus == Focus::RightPanel
                && matches!(app.right_panel, RightPanelView::Edit) =>
        {
            match &app.active_editor {
                Some(RightEditor::Chapter(ch)) | Some(RightEditor::Note(ch)) if ch.insert_mode => {
                    CursorShape::Bar
                }
                Some(RightEditor::Chapter(_)) | Some(RightEditor::Note(_)) => CursorShape::Block,
                Some(RightEditor::Project(_)) => CursorShape::Bar,
                Some(RightEditor::Dom(dom)) if dom.editing_title => CursorShape::Bar,
                _ => CursorShape::Default,
            }
        }
        _ => CursorShape::Default,
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        SetCursorStyle::DefaultUserShape,
        LeaveAlternateScreen
    );
}

fn spawn_external_editor(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    req: &ExternalEditRequest,
) -> Result<(), String> {
    let editor_raw = env::var("EDITOR")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "vim".to_owned());
    let mut parts = editor_raw.split_whitespace();
    let bin = parts
        .next()
        .ok_or_else(|| "EDITOR is empty".to_owned())?;
    let extra_args: Vec<&str> = parts.collect();

    let base_name = std::path::Path::new(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin);
    let supports_plus_line = matches!(base_name, "vim" | "nvim" | "vi" | "view" | "nano");

    restore_terminal();
    let _ = terminal.show_cursor();

    let mut cmd = Command::new(bin);
    cmd.args(extra_args);
    if supports_plus_line && let Some(line) = req.line {
        cmd.arg(format!("+{line}"));
    }
    cmd.arg(&req.path);
    let status = cmd.status();

    let _ = enable_raw_mode();
    let _ = execute!(terminal.backend_mut(), EnterAlternateScreen);
    let _ = terminal.clear();

    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("Editor '{bin}' exited with status {s}")),
        Err(e) => Err(format!("Failed to launch editor '{bin}': {e}")),
    }
}

fn main() -> anyhow::Result<()> {
    let cwd = env::current_dir()?;
    let config = Config::from_xdg(cwd);
    let repo = Repository::init(config.clone())?;

    if let Some(subcmd) = env::args().nth(1) {
        match subcmd.as_str() {
            "login" => {
                copinote::remote::oauth::login_interactive(&config.storage_root)
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!("Signed in to Google Drive.");
                if let Some(client) =
                    copinote::remote::gdrive::GoogleDriveClient::from_storage_root(
                        &config.storage_root,
                    )
                {
                    match copinote::remote::sync::reconcile_once(&config.storage_root, &client) {
                        Ok(s) => println!(
                            "Initial sync complete (pushed: {}, pulled: {}, conflicts: {}).",
                            s.pushed, s.pulled, s.conflicts
                        ),
                        Err(err) => eprintln!("Initial sync skipped (using local fallback): {err}"),
                    }
                }
                return Ok(());
            }
            "auth" => {
                if env::args().nth(2).is_some() {
                    anyhow::bail!("`copinote auth` does not accept extra arguments.");
                }
                copinote::remote::oauth::reauth_interactive(&config.storage_root)
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!("Signed in to Google Drive with updated credentials.");
                if let Some(client) =
                    copinote::remote::gdrive::GoogleDriveClient::from_storage_root(
                        &config.storage_root,
                    )
                {
                    match copinote::remote::sync::reconcile_once(&config.storage_root, &client) {
                        Ok(s) => println!(
                            "Initial sync complete (pushed: {}, pulled: {}, conflicts: {}).",
                            s.pushed, s.pulled, s.conflicts
                        ),
                        Err(err) => eprintln!("Initial sync skipped (using local fallback): {err}"),
                    }
                }
                return Ok(());
            }
            "logout" => {
                copinote::remote::oauth::delete_token(&config.storage_root)
                    .map_err(|e| anyhow::anyhow!(e))?;
                copinote::remote::sync::SyncStateFile::delete(&config.storage_root)
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!("Signed out from Google Drive (local files kept).");
                return Ok(());
            }
            "sync" => {
                let Some(client) = copinote::remote::gdrive::GoogleDriveClient::from_storage_root(
                    &config.storage_root,
                ) else {
                    anyhow::bail!("Not signed in to Google Drive. Run `copinote login` first.");
                };
                let s = copinote::remote::sync::reconcile_once(&config.storage_root, &client)
                    .map_err(|e| anyhow::anyhow!(e))?;
                println!(
                    "Synced (pushed: {}, pulled: {}, deleted_remote: {}, conflicts: {}).",
                    s.pushed, s.pulled, s.deleted_remote, s.conflicts
                );
                return Ok(());
            }
            "clean" => {
                let (files, bytes) =
                    copinote::pdf::cache::clear_all_rendered_page_pngs(&config.projects_dir());
                let mb = bytes as f64 / (1024.0 * 1024.0);
                println!("Cleaned {files} cached PDF page image(s) ({mb:.1} MB).");
                return Ok(());
            }
            "update" => {
                if env::args().nth(2).is_some() {
                    anyhow::bail!("`copinote update` does not accept extra arguments.");
                }
                copinote::update::run_update().map_err(|e| anyhow::anyhow!(e))?;
                return Ok(());
            }
            other => {
                anyhow::bail!(
                    "Unknown subcommand: {other} (expected login, auth, logout, sync, clean, or update)"
                );
            }
        }
    }

    let mut app = App::new(repo)?;
    let has_remote_sync = if let Some(client) =
        copinote::remote::gdrive::GoogleDriveClient::from_storage_root(&config.storage_root)
    {
        app.enable_remote_sync(std::sync::Arc::new(client));
        true
    } else {
        false
    };
    app.set_update_rx(copinote::update::spawn_update_check());

    let prev_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::from_fontsize((8, 16)));
    // Inside tmux, stdio font-size queries often fail and silently fall back to (8, 16).
    // Prefer real kernel TIOCGWINSZ pixel dimensions when available.
    if picker.font_size() == (8, 16)
        && let Ok(ws) = crossterm::terminal::window_size()
        && ws.width > 0
        && ws.height > 0
        && ws.columns > 0
        && ws.rows > 0
    {
        let fw = (ws.width / ws.columns).max(1);
        let fh = (ws.height / ws.rows).max(1);
        let proto = picker.protocol_type();
        picker = Picker::from_fontsize((fw, fh));
        picker.set_protocol_type(proto);
    }
    if let Ok(raw_size) = env::var("COPINOTE_FONT_SIZE")
        && let Some((w, h)) = parse_font_size(&raw_size)
    {
        let proto = picker.protocol_type();
        picker = Picker::from_fontsize((w, h));
        picker.set_protocol_type(proto);
    }
    let proto = env::var("COPINOTE_IMAGE_PROTOCOL")
        .ok()
        .and_then(|raw| parse_image_protocol(&raw))
        .unwrap_or(ProtocolType::Sixel);
    picker.set_protocol_type(proto);
    app.set_picker(picker);

    let mut current_shape = CursorShape::Default;
    let mut prev_overlay = false;
    let mut needs_redraw = true;
    let mut last_activity = Instant::now();
    const IDLE_IMAGE_RELEASE: Duration = Duration::from_secs(30);

    let run_result = (|| -> anyhow::Result<()> {
        loop {
            if app.poll_prefetch_results() {
                needs_redraw = true;
            }
            if app.poll_sync_status() {
                needs_redraw = true;
            }
            if app.poll_update_notice() {
                needs_redraw = true;
            }
            if app.poll_pty_editor() {
                current_shape = CursorShape::Default;
                needs_redraw = true;
            }
            if let Some(req) = app.pending_external_edit.take() {
                let size = terminal.size().unwrap_or_default();
                let right_w = ((size.width as usize * 60) / 100).saturating_sub(2) as u16;
                let right_h = size.height.saturating_sub(6).max(4);
                if let Err(err) = app.start_pty_editor(req.clone(), right_h, right_w.max(12)) {
                    // Fallback to full-screen external editor if PTY launch fails.
                    if let Err(fb_err) = spawn_external_editor(&mut terminal, &req) {
                        app.set_status(StatusLevel::Error, format!("{err} (fallback failed: {fb_err})"));
                    }
                    app.finish_external_edit(&req);
                }
                current_shape = CursorShape::Default;
                last_activity = Instant::now();
                needs_redraw = true;
            }
            if last_activity.elapsed() >= IDLE_IMAGE_RELEASE {
                app.release_idle_composited_image();
            }

            if needs_redraw {
                let has_overlay = app.show_floating_browser
                    || matches!(app.mode, Mode::Help | Mode::ConfirmQuit | Mode::FuzzySearch)
                    || (app.update_notice.is_some() && !app.update_notice_dismissed);
                if prev_overlay && !has_overlay {
                    // Force Ratatui to re-emit Sixel/Kitty sequences after any popup closes.
                    terminal.clear()?;
                }
                prev_overlay = has_overlay;

                let next_shape = desired_cursor_shape(&app);
                if next_shape != current_shape {
                    execute!(terminal.backend_mut(), next_shape.to_crossterm())?;
                    current_shape = next_shape;
                }
                terminal.draw(|frame| ui::render(frame, &mut app))?;
                needs_redraw = false;
            }

            if app.should_quit {
                break;
            }

            if event::poll(Duration::from_millis(50))? {
                loop {
                    match event::read()? {
                        Event::Key(key) if key.kind == KeyEventKind::Press => {
                            last_activity = Instant::now();
                            if app.focus == Focus::RightPanel
                                && let Some(pty) = app.pty_editor.as_ref()
                            {
                                pty.send_key(key);
                            } else {
                                app.handle_key_event(key);
                            }
                            needs_redraw = true;
                            if app.should_quit {
                                break;
                            }
                        }
                        Event::Resize(w, h) => {
                            last_activity = Instant::now();
                            if let Some(pty) = app.pty_editor.as_mut() {
                                let right_w = ((w as usize * 60) / 100).saturating_sub(2) as u16;
                                let right_h = h.saturating_sub(6).max(4);
                                pty.resize(right_h, right_w.max(12));
                            }
                            needs_redraw = true;
                        }
                        _ => {}
                    }
                    if !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();

    restore_terminal();
    terminal.show_cursor()?;

    if has_remote_sync
        && let Ok(exe) = env::current_exe()
    {
        let _ = Command::new(exe)
            .arg("sync")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    run_result
}
