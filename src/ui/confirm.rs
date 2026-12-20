use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::App;

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

pub fn render_delete_confirm(frame: &mut Frame, app: &App) {
    let Some(pending) = &app.pending_delete else {
        return;
    };
    let area = centered_rect(60, 22, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Confirm Delete ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red).add_modifier(Modifier::BOLD));

    let text = format!("{}\n\nPress y to confirm, n or Esc to cancel.", pending.prompt);
    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

pub fn render_quit_confirm(frame: &mut Frame) {
    let area = centered_rect(58, 22, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Unsaved Changes ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD));

    let text = "You have unsaved changes in the right-panel editor.\n\nPress s to save & quit, y to discard & quit, or n / Esc to cancel.";
    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

pub fn render_help_popup(frame: &mut Frame) {
    let area = centered_rect(66, 62, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Help — Keybindings & Commands ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let text = "\
Normal Mode:\n  \
  j / k         Move down / up\n  \
  <n>j / <n>k   Count-prefixed movement\n  \
  gg / G        Jump to top / bottom\n  \
  l / Enter     Expand node or open PDF\n  \
  h             Collapse node or jump to parent\n  \
  Tab           Cycle focus (Browser -> Preview -> Panel)\n  \
  /             Enter Command mode\n  \
  Esc           Clear pending count\n\n\
Commands:\n  \
  /project <name>   Create project\n  \
  /pdf [start-dir]  Open external file explorer to pick a PDF\n  \
  /open [pdf-path]  Open PDF in read-only view\n  \
  /edit             Edit selected entity in right panel\n  \
  /chapter <title>  Create chapter in selected DOM\n  \
  /del              Delete selected entity (or active underline)\n  \
  /w                Save current changes\n  \
  /help             Toggle this overlay\n  \
  /q                Quit\n\n\
Press Esc, q, or Enter to close.";

    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}
