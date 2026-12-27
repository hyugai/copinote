pub mod browser;
pub mod command_bar;
pub mod confirm;
pub mod editor;
pub mod pdf_view;
pub mod right_panel;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};

use crate::app::{App, Focus, Mode, RightPanelView};

pub fn render(frame: &mut Frame, app: &mut App) {
    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(3),
        ])
        .split(frame.area());

    let left_area = match app.right_panel {
        RightPanelView::Hidden => root_chunks[0],
        RightPanelView::OpenDom { .. } | RightPanelView::Edit => {
            let main_chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
                .split(root_chunks[0]);
            right_panel::render(frame, main_chunks[1], app);
            main_chunks[0]
        }
    };

    if app.is_focus_mode() {
        let live_focused = app.focus == Focus::LiveNote;
        if app.is_editing_in_focus_mode()
            && let Some(
                crate::editor::RightEditor::Chapter(ch) | crate::editor::RightEditor::Note(ch),
            ) = app.active_editor.as_ref()
        {
            let edit_border = if live_focused {
                ratatui::style::Style::default().fg(ratatui::style::Color::Magenta)
            } else {
                ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray)
            };
            editor::render_chapter_editor(frame, left_area, edit_border, ch, live_focused, false);
        } else {
            let live_border = if !live_focused {
                ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray)
            } else {
                ratatui::style::Style::default().fg(ratatui::style::Color::Cyan)
            };
            if let Some(live) = app.live_note.as_ref() {
                editor::render_chapter_editor(
                    frame,
                    left_area,
                    live_border,
                    live,
                    live_focused,
                    true,
                );
            } else {
                let empty_note = ratatui::widgets::Paragraph::new("No chapter notes yet.")
                    .style(ratatui::style::Style::default().fg(ratatui::style::Color::DarkGray))
                    .block(
                        ratatui::widgets::Block::default()
                            .title(" Live Note ")
                            .borders(ratatui::widgets::Borders::ALL)
                            .border_style(live_border),
                    );
                frame.render_widget(empty_note, left_area);
            }
        }
        if app.show_floating_browser {
            browser::render_floating(frame, left_area, app);
        }
    } else {
        browser::render(frame, left_area, app);
    }

    command_bar::render_status_bar(frame, root_chunks[1], app);
    if matches!(app.mode, Mode::FuzzySearch) {
        command_bar::dim_background(frame, frame.area());
    }
    command_bar::render_command_box(frame, root_chunks[2], app);
    command_bar::render_suggestions_popup(frame, root_chunks[2], app);
    command_bar::render_fuzzy_popup(frame, root_chunks[2], app);

    match app.mode {
        Mode::ConfirmQuit => confirm::render_quit_confirm(frame),
        Mode::Help => confirm::render_help_popup(frame),
        Mode::Normal
        | Mode::Command
        | Mode::FuzzySearch
        | Mode::Visual
        | Mode::VisualBlock
        | Mode::ConfirmDelete => {}
    }

    if let Some(notice) = app.update_notice.as_ref()
        && !app.update_notice_dismissed
        && !matches!(app.mode, Mode::ConfirmQuit | Mode::Help | Mode::FuzzySearch)
    {
        confirm::render_update_notice(frame, notice);
    }
}
