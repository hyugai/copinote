use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Focus};

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let focused = app.focus == Focus::Preview;
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let block = Block::default()
        .title(" Live Preview ")
        .borders(Borders::ALL)
        .border_style(border_style);

    let paragraph = Paragraph::new(app.preview_text.as_str())
        .block(block)
        .wrap(Wrap { trim: false })
        .scroll((app.preview_scroll.min(u16::MAX as usize) as u16, 0));

    frame.render_widget(paragraph, area);
}
