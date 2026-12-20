pub mod browser;
pub mod command_bar;
pub mod confirm;
pub mod editor;
pub mod pdf_view;
pub mod preview;
pub mod right_panel;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};

use crate::app::{App, Mode};

pub fn render(frame: &mut Frame, app: &mut App) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(frame.area());

    let main_panels = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(outer[0]);

    let left_panels = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(main_panels[0]);

    browser::render(frame, left_panels[0], app);
    preview::render(frame, left_panels[1], app);
    right_panel::render(frame, main_panels[1], app);
    command_bar::render(frame, outer[1], app);

    match app.mode {
        Mode::ConfirmDelete => confirm::render_delete_confirm(frame, app),
        Mode::ConfirmQuit => confirm::render_quit_confirm(frame),
        Mode::Help => confirm::render_help_popup(frame),
        Mode::Normal | Mode::Command => {}
    }
}
