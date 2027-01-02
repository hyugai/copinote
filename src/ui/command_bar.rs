use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};

use crate::app::{App, Focus, Mode, RightPanelView, StatusLevel};
use crate::command::{autocomplete_candidate, command_takes_args, suggest_commands};
use crate::editor::{EditorVisualKind, RightEditor};
use crate::remote::SyncStatus;

pub fn render_status_bar(frame: &mut Frame, area: Rect, app: &App) {
    let chapter_visual = match &app.active_editor {
        Some(RightEditor::Chapter(ch)) | Some(RightEditor::Note(ch)) => {
            ch.visual.as_ref().map(|v| v.kind)
        }
        _ => None,
    };
    let is_editing_focus_left = app.focus == Focus::LiveNote && app.is_editing_in_focus_mode();
    let is_live_note =
        app.focus == Focus::LiveNote && app.is_note_in_left_panel() && !is_editing_focus_left;
    let is_pty_editing = app.focus == Focus::RightPanel && app.pty_editor.is_some();
    let is_chapter_insert = matches!(
        app.active_editor,
        Some(RightEditor::Chapter(ref ch)) | Some(RightEditor::Note(ref ch)) if ch.insert_mode
    );
    let is_editing = (app.focus == Focus::RightPanel
        && matches!(app.right_panel, RightPanelView::Edit)
        && app.active_editor.is_some())
        || is_editing_focus_left;
    let is_annotating = app.focus == Focus::RightPanel
        && matches!(app.right_panel, RightPanelView::OpenDom { .. })
        && app.pdf_viewer.as_ref().is_some_and(|v| v.annotate.active);
    let is_annotate_visual = is_annotating
        && app
            .pdf_viewer
            .as_ref()
            .is_some_and(|v| v.annotate.visual_anchor.is_some());

    let (mode_label, mode_color) = match app.mode {
        Mode::Command => (" COMMAND ", Color::Yellow),
        Mode::FuzzySearch if app.focus_content_search || app.global_search_only => {
            (" SEARCH ", Color::Cyan)
        }
        Mode::FuzzySearch => (" FUZZY ", Color::Cyan),
        Mode::Visual => (" VIM VISUAL ", Color::LightMagenta),
        Mode::VisualBlock => (" VIM V-BLOCK ", Color::LightMagenta),
        Mode::ConfirmDelete => (" DELETE ", Color::Red),
        Mode::ConfirmPaste => (" PASTE ", Color::Cyan),
        Mode::ConfirmQuit => (" CONFIRM ", Color::Yellow),
        Mode::Help => (" HELP ", Color::Yellow),
        Mode::Normal if is_pty_editing => (" VIM ", Color::Magenta),
        Mode::Normal if is_editing && is_chapter_insert => (" VIM INSERT ", Color::Green),
        Mode::Normal if is_editing && chapter_visual == Some(EditorVisualKind::Block) => {
            (" VIM V-BLOCK ", Color::LightMagenta)
        }
        Mode::Normal if is_editing && chapter_visual == Some(EditorVisualKind::Char) => {
            (" VIM VISUAL ", Color::LightMagenta)
        }
        Mode::Normal if is_editing => (" VIM NORMAL ", Color::Magenta),
        Mode::Normal if is_live_note => (" NORMAL ", Color::Cyan),
        Mode::Normal if is_annotate_visual => (" VIM VISUAL ", Color::LightMagenta),
        Mode::Normal if is_annotating => (" INSERT ", Color::Green),
        Mode::Normal
            if app.focus == Focus::RightPanel
                && matches!(app.right_panel, RightPanelView::OpenDom { .. }) =>
        {
            (" NORMAL ", Color::Cyan)
        }
        Mode::Normal if app.focus == Focus::RightPanel => (" PANEL ", Color::Cyan),
        Mode::Normal => (" NORMAL ", Color::Cyan),
    };

    let breadcrumb = app.cached_breadcrumb.as_str();

    let (sync_label, sync_style) = remote_sync_indicator(app.sync_status);
    let mut spans = vec![
        Span::styled(
            mode_label,
            Style::default()
                .bg(mode_color)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(sync_label, sync_style),
        Span::raw(" "),
        Span::styled(breadcrumb, Style::default().fg(Color::White)),
    ];

    if app.is_dirty() {
        spans.push(Span::styled(
            " *",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if !app.count_buffer.is_empty() {
        spans.push(Span::styled(
            format!(" [{}]", app.count_buffer),
            Style::default().fg(Color::Yellow),
        ));
    } else if app.pending_g {
        spans.push(Span::styled(" [g]", Style::default().fg(Color::Yellow)));
    } else if app.pending_d {
        spans.push(Span::styled(" [d]", Style::default().fg(Color::Yellow)));
    } else if app.pending_y {
        spans.push(Span::styled(" [y]", Style::default().fg(Color::Yellow)));
    } else if app.pending_f {
        spans.push(Span::styled(" [f]", Style::default().fg(Color::Yellow)));
    }

    if let Some(msg) = app
        .status
        .as_ref()
        .filter(|m| m.level == StatusLevel::Error)
    {
        let style = Style::default().fg(Color::Red).add_modifier(Modifier::BOLD);
        spans.push(Span::raw("  |  "));
        spans.push(Span::styled(msg.text.as_str(), style));
    } else {
        let hints = match app.mode {
            Mode::Command => "  |  Enter: complete/run  Tab: complete  Esc: cancel",
            Mode::FuzzySearch => "  |  type to filter  Tab/S-Tab: move  Enter: jump  Esc: cancel",
            Mode::Visual | Mode::VisualBlock => {
                "  |  j/k gg/G: select  o: swap  y: yank  p: paste  d/x: del  Esc: cancel"
            }
            Mode::ConfirmDelete => "  |  y: confirm  n/Esc: cancel",
            Mode::ConfirmPaste => "  |  s: same-level  n: nested  Esc: cancel",
            Mode::ConfirmQuit => "  |  s: save & quit  y: discard  n/Esc: cancel",
            Mode::Help => "  |  Esc/q/Enter: close",
            Mode::Normal if is_editing && is_chapter_insert => "  |  Esc: Vim normal",
            Mode::Normal if is_editing && chapter_visual.is_some() => {
                "  |  h/j/k/l 0/$ gg/G  y: yank  d/x: del  o: swap  Esc: normal"
            }
            Mode::Normal if is_pty_editing => "  |  embedded $EDITOR (:w save, :q/:wq close)",
            Mode::Normal if is_live_note => {
                "  |  j/k: scroll  ff: notes  Tab: panel  Esc/q: browser  /: cmd"
            }
            Mode::Normal if is_editing && is_editing_focus_left => {
                "  |  i/a/o: insert  v/Ctrl+Q: visual  f/F: search  :w/:q/:q!/:wq"
            }
            Mode::Normal if is_editing => {
                "  |  i/a/o: insert  v/Ctrl+Q: visual  f/F: search  :w/:q/:wq  Esc: browser"
            }
            Mode::Normal if is_annotating => {
                "  |  h/j/k/l gg/G/$ v: vis u: ul x: rm c: cite :w/:q/:q!/:wq"
            }
            Mode::Normal if app.has_open_pdf() => {
                "  |  j/k: scroll  Up/Dn: page  +/-: zoom  t: text  /edit: annotate  ff: search  n/N: next/prev  Tab: panel  Esc/q: close"
            }
            Mode::Normal if app.has_right_panel() => {
                "  |  j/k: move  h/l: fold  yy/p/dd  v/Ctrl+Q: visual  Tab: panel  Esc: close  /: cmd"
            }
            Mode::Normal => {
                "  |  j/k: move  h/l: fold  yy/p/dd  v/Ctrl+Q: visual  ff: fuzzy  /: cmd  /help"
            }
        };
        spans.push(Span::styled(hints, Style::default().fg(Color::DarkGray)));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn remote_sync_indicator(status: SyncStatus) -> (&'static str, Style) {
    let (label, color) = match status {
        SyncStatus::Unauthenticated => ("[Local]", Color::Gray),
        SyncStatus::Syncing => ("[Syncing]", Color::Yellow),
        SyncStatus::Synced => ("[GDrive]", Color::Green),
        SyncStatus::Offline => ("[Local]", Color::Red),
    };
    (label, Style::default().fg(color).add_modifier(Modifier::BOLD))
}

fn case_insensitive_suffix<'a>(candidate: &'a str, typed: &str) -> Option<&'a str> {
    let mut c_chars = candidate.char_indices();
    for t in typed.chars() {
        let (_, c) = c_chars.next()?;
        if !c.to_lowercase().eq(t.to_lowercase()) {
            return None;
        }
    }
    let next_idx = c_chars.next().map(|(i, _)| i).unwrap_or(candidate.len());
    Some(&candidate[next_idx..])
}

/// Renders the persistent 3-line bordered bottom Command input box
/// (active in Command, FuzzySearch, or inline ConfirmDelete mode).
pub fn render_command_box(frame: &mut Frame, area: Rect, app: &App) {
    let (border_style, title, content) = match app.mode {
        Mode::Command => {
            let mut spans = vec![Span::styled(
                app.command_input.as_str(),
                Style::default().fg(Color::White),
            )];
            if let Some(cmd_name) = autocomplete_candidate(&app.command_input) {
                let typed = app
                    .command_input
                    .trim_start()
                    .strip_prefix('/')
                    .unwrap_or(app.command_input.trim_start());
                let typed_len = typed.chars().count();
                let suffix: String = cmd_name.chars().skip(typed_len).collect();
                if !suffix.is_empty() {
                    let tail = if command_takes_args(cmd_name) {
                        format!("{suffix} ")
                    } else {
                        suffix
                    };
                    spans.push(Span::styled(tail, Style::default().fg(Color::DarkGray)));
                }
            } else if let Some(arg) = app.create_command_arg() {
                let candidates = app.create_inline_hint_candidates();
                if let Some(idx) = app.command_hint_idx
                    && let Some(cand) = candidates.get(idx)
                {
                    let active_style = Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD);
                    if let Some(rest) = case_insensitive_suffix(cand, arg) {
                        spans.push(Span::styled(rest.to_owned(), active_style));
                    } else {
                        spans.push(Span::styled(format!(" -> {cand}"), active_style));
                    }
                } else if !arg.is_empty()
                    && !arg.ends_with('/')
                    && let Some(first) = candidates.first()
                {
                    if let Some(rest) = case_insensitive_suffix(first, arg) {
                        spans.push(Span::styled(
                            rest.to_owned(),
                            Style::default().fg(Color::Gray),
                        ));
                    } else {
                        spans.push(Span::styled(
                            format!(" -> {first}"),
                            Style::default().fg(Color::Gray),
                        ));
                    }
                }
            }
            let title = if app.command_input.trim_start().starts_with(':') {
                " Ex Command (:w, :q, :q!, :wq | Esc: cancel) "
            } else {
                " Command (Enter: complete/run | Tab: complete | Esc: cancel) "
            };
            (Style::default().fg(Color::Yellow), title, Line::from(spans))
        }
        Mode::FuzzySearch => (
            Style::default().fg(Color::Cyan),
            if app.focus_content_search {
                " PDF Content Search (Tab/S-Tab: move | Enter: jump | Esc: cancel) "
            } else if app.global_search_only {
                " Global Note Search (Tab/S-Tab: move | Enter: jump | Esc: cancel) "
            } else {
                " Fuzzy Search (Tab/S-Tab: move | Enter: jump | Esc: cancel) "
            },
            Line::from(vec![
                Span::styled(
                    "> ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(app.fuzzy_input.as_str()),
            ]),
        ),
        Mode::ConfirmDelete => {
            let label = app
                .pending_delete
                .as_ref()
                .map(|p| p.prompt.as_str())
                .unwrap_or("Delete selected item? [y/N]");
            (
                Style::default().fg(Color::Red),
                " Confirm Delete ",
                Line::from(Span::styled(
                    label,
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )),
            )
        }
        Mode::ConfirmPaste => {
            let label = app
                .pending_paste
                .as_ref()
                .map(|p| p.prompt.as_str())
                .unwrap_or("Paste as [s] same-level or [n] nested? [Esc] cancel");
            (
                Style::default().fg(Color::Cyan),
                " Paste Mode ",
                Line::from(Span::styled(
                    label,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )),
            )
        }
        _ => (
            Style::default().fg(Color::DarkGray),
            " Command ",
            Line::from(Span::styled(
                "Press / for commands (/project, /pdf, /note, /open, /details, /refresh, /edit, /chapter, /del, /help), :w/:q/:wq, or q to quit",
                Style::default().fg(Color::DarkGray),
            )),
        ),
    };

    if matches!(app.mode, Mode::FuzzySearch) {
        frame.render_widget(Clear, area);
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(Paragraph::new(content).block(block), area);

    if matches!(app.mode, Mode::Command) && inner.width > 0 && inner.height > 0 {
        let x = inner
            .x
            .saturating_add((app.command_cursor as u16).min(inner.width.saturating_sub(1)));
        frame.set_cursor_position(Position::new(x, inner.y));
    } else if matches!(app.mode, Mode::FuzzySearch) && inner.width > 0 && inner.height > 0 {
        let x = inner
            .x
            .saturating_add((2 + app.fuzzy_cursor as u16).min(inner.width.saturating_sub(1)));
        frame.set_cursor_position(Position::new(x, inner.y));
    }
}

/// Dims every cell currently rendered in the frame buffer (used behind fuzzy search).
pub fn dim_background(frame: &mut Frame, area: Rect) {
    let buf = frame.buffer_mut();
    let dim_area = area.intersection(*buf.area());
    for y in dim_area.top()..dim_area.bottom() {
        for x in dim_area.left()..dim_area.right() {
            let cell = &mut buf[(x, y)];
            cell.set_fg(Color::DarkGray);
            cell.set_bg(Color::Reset);
            cell.modifier.insert(Modifier::DIM);
        }
    }
}

/// Renders the autocomplete popup directly above the bottom Command box when typing `/...`.
pub fn render_suggestions_popup(frame: &mut Frame, command_area: Rect, app: &App) {
    if !matches!(app.mode, Mode::Command) || app.command_input.trim_start().starts_with(':') {
        return;
    }

    if app.create_command_arg().is_some() {
        let entries = app.create_inline_hint_entries();
        if entries.is_empty() {
            return;
        }
        let popup_title = if app.command_input.trim_start().starts_with("/note ") {
            " Target "
        } else {
            " Projects "
        };
        let max_rows = entries.len().min(8);
        let height = (max_rows as u16) + 2;
        if command_area.y < height {
            return;
        }
        let max_len = entries
            .iter()
            .take(max_rows)
            .map(|(path, _)| path.chars().count())
            .max()
            .unwrap_or(8);
        let width = ((max_len + 6) as u16).max(14).min(command_area.width);
        let popup_area = Rect::new(command_area.x, command_area.y - height, width, height);
        let active_idx = Some(app.command_hint_idx.unwrap_or(0));
        let items: Vec<ListItem> = entries
            .iter()
            .take(max_rows)
            .enumerate()
            .map(|(idx, (path, _))| {
                let is_active = active_idx == Some(idx);
                let prefix = if is_active { "> " } else { "  " };
                let item_style = if is_active {
                    Style::default().bg(Color::DarkGray)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        prefix,
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        path.clone(),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]))
                .style(item_style)
            })
            .collect();
        frame.render_widget(Clear, popup_area);
        let list = List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(popup_title),
        );
        frame.render_widget(list, popup_area);
        return;
    }

    let matches = suggest_commands(&app.command_input);
    if matches.is_empty() {
        return;
    }

    let height = (matches.len() as u16) + 2;
    if command_area.y < height {
        return;
    }
    let width = command_area.width.min(68);
    let popup_area = Rect::new(command_area.x, command_area.y - height, width, height);

    let has_suggestion = autocomplete_candidate(&app.command_input).is_some();
    let items: Vec<ListItem> = matches
        .iter()
        .enumerate()
        .map(|(idx, (usage, desc))| {
            let prefix = if has_suggestion && idx == 0 { "> " } else { "  " };
            let item_style = if has_suggestion && idx == 0 {
                Style::default().bg(Color::DarkGray)
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    prefix,
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("/{usage:<10}"),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(*desc, Style::default().fg(Color::Gray)),
            ]))
            .style(item_style)
        })
        .collect();

    frame.render_widget(Clear, popup_area);
    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow))
            .title(" Commands "),
    );
    frame.render_widget(list, popup_area);
}

/// Renders the live fuzzy-search results popup directly above the bottom Command box.
pub fn render_fuzzy_popup(frame: &mut Frame, command_area: Rect, app: &App) {
    if !matches!(app.mode, Mode::FuzzySearch) || app.fuzzy_input.is_empty() {
        return;
    }

    let matches = app.fuzzy_matches();
    let total = matches.len();
    let selected = if total == 0 {
        0
    } else {
        app.fuzzy_selected.min(total - 1)
    };
    let count_label = if total == 0 {
        "0/0".to_owned()
    } else {
        format!("{}/{total}", selected + 1)
    };

    let content_rows = (total.max(1) as u16).min(10);
    let height = content_rows + 2;
    if command_area.y < height || command_area.width < 12 {
        return;
    }
    let popup_area = Rect::new(
        command_area.x,
        command_area.y - height,
        command_area.width,
        height,
    );

    frame.render_widget(Clear, popup_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(format!(" Results ({count_label}) "));
    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if matches.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "No matching items",
                Style::default().fg(Color::DarkGray),
            )),
            inner,
        );
    } else {
        let items: Vec<ListItem> = matches
            .iter()
            .map(|m| {
                let mut spans = vec![
                    Span::styled(m.name.clone(), Style::default().fg(Color::White)),
                    Span::raw("  "),
                    Span::styled(m.breadcrumb.clone(), Style::default().fg(Color::DarkGray)),
                ];
                if let (Some(page_num), Some(snippet)) = (m.matched_page, m.snippet.as_deref()) {
                    spans.push(Span::styled(
                        format!(" p.{page_num}  "),
                        Style::default().fg(Color::Yellow),
                    ));
                    spans.push(Span::styled(
                        snippet.to_owned(),
                        Style::default().fg(Color::Gray),
                    ));
                } else if let (Some(line_idx), Some(snippet)) =
                    (m.matched_line, m.snippet.as_deref())
                {
                    spans.push(Span::styled(
                        format!(":{}  ", line_idx + 1),
                        Style::default().fg(Color::Yellow),
                    ));
                    spans.push(Span::styled(
                        snippet.to_owned(),
                        Style::default().fg(Color::Gray),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let mut list_state = ListState::default();
        list_state.select(Some(selected));
        let list = List::new(items).highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
        frame.render_stateful_widget(list, inner, &mut list_state);
    }
}
