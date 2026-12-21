pub mod browser;
pub mod command_bar;
pub mod confirm;
pub mod editor;
pub mod pdf_view;
pub mod preview;
pub mod right_panel;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};

use crate::app::{App, Mode, RightPanelView};

pub fn render(frame: &mut Frame, app: &mut App) {
    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(3),
        ])
        .split(frame.area());

    if app.pdf_fullscreen && matches!(app.right_panel, RightPanelView::OpenDom { .. }) {
        right_panel::render(frame, root_chunks[0], app);
    } else {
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

        if app.show_preview {
            let left_panels = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(left_area);

            browser::render(frame, left_panels[0], app);
            preview::render(frame, left_panels[1], app);
        } else {
            browser::render(frame, left_area, app);
        }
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
}
