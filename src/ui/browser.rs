use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, EntityRef, Focus, format_gutter_cell};

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let focused = app.focus == Focus::Browser;
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let block = Block::default()
        .title(" Browser ")
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.nodes.is_empty() {
        let empty = Paragraph::new(Line::from(Span::styled(
            "  No projects yet. Press / then type: project <name>",
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(empty, inner);
        return;
    }

    let visible_height = inner.height as usize;
    let total = app.nodes.len();
    let scroll_offset = if app.cursor >= visible_height && visible_height > 0 {
        app.cursor + 1 - visible_height
    } else {
        0
    };

    let lines: Vec<Line> = app
        .nodes
        .iter()
        .enumerate()
        .skip(scroll_offset)
        .take(visible_height)
        .map(|(idx, node)| {
            let gutter = format_gutter_cell(idx, app.cursor, total);
            let gutter_style = if gutter.is_current {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };

            let indent = "  ".repeat(node.depth);
            let marker = if node.expandable {
                if node.expanded { "▾ " } else { "▸ " }
            } else {
                "  "
            };
            let label = match &node.entity {
                EntityRef::Project { name, .. } => name.clone(),
                EntityRef::Dom { title, .. } => title.clone(),
                EntityRef::Pdf { filename, .. } => filename.clone(),
                EntityRef::Chapter { display_name, .. } => display_name.clone(),
            };

            let row_style = if gutter.is_current && focused {
                Style::default()
                    .bg(Color::Rgb(35, 45, 65))
                    .add_modifier(Modifier::BOLD)
            } else if gutter.is_current {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };

            let entity_color = match &node.entity {
                EntityRef::Project { .. } => Color::Cyan,
                EntityRef::Dom { .. } => Color::Green,
                EntityRef::Pdf { .. } => Color::Magenta,
                EntityRef::Chapter { .. } => Color::White,
            };

            Line::from(vec![
                Span::styled(gutter.text, gutter_style),
                Span::styled(
                    format!("{indent}{marker}{label}"),
                    row_style.fg(entity_color),
                ),
            ])
        })
        .collect();

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}
