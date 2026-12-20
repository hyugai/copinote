use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::{App, Mode, StatusLevel};
use crate::command::suggest_commands;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    if app.mode == Mode::Command {
        let line = Line::from(vec![
            Span::styled(
                "/",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(app.command_input.as_str()),
        ]);
        let paragraph = Paragraph::new(line).style(Style::default().bg(Color::Rgb(25, 25, 35)));
        frame.render_widget(paragraph, area);

        let cursor_x = area
            .x
            .saturating_add(1 + app.command_input.chars().count() as u16)
            .min(area.right().saturating_sub(1));
        frame.set_cursor_position((cursor_x, area.y));
        render_suggestions_popup(frame, area, &app.command_input);
        return;
    }

    let mut badge = format!(" {} | {}", app.mode.label(), app.focus.label());
    if app.is_dirty() {
        badge.push_str(" | *");
    }
    if !app.count_buffer.is_empty() {
        badge.push_str(&format!(" | {}", app.count_buffer));
    } else if app.pending_g {
        badge.push_str(" | g");
    }
    badge.push(' ');

    let (status_text, status_style) = match &app.status {
        Some(msg) if msg.level == StatusLevel::Error => (
            msg.text.as_str(),
            Style::default().fg(Color::LightRed),
        ),
        Some(msg) => (msg.text.as_str(), Style::default().fg(Color::Gray)),
        None => ("", Style::default()),
    };

    let line = Line::from(vec![
        Span::styled(
            badge,
            Style::default()
                .bg(Color::Cyan)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(status_text, status_style),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}

fn render_suggestions_popup(frame: &mut Frame, input_area: Rect, input: &str) {
    let suggestions = suggest_commands(input);
    if suggestions.is_empty() || input_area.y < 3 {
        return;
    }

    let max_rows = (input_area.y.saturating_sub(2) as usize).min(suggestions.len());
    let height = (max_rows as u16) + 2;
    let width = input_area.width.min(68);
    let popup_area = Rect {
        x: input_area.x,
        y: input_area.y.saturating_sub(height),
        width,
        height,
    };

    frame.render_widget(Clear, popup_area);
    let block = Block::default()
        .title(" Commands (Tab to complete) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let lines: Vec<Line> = suggestions
        .into_iter()
        .take(max_rows)
        .map(|(usage, desc)| {
            Line::from(vec![
                Span::styled(
                    format!(" /{usage:<18}"),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(desc, Style::default().fg(Color::Gray)),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(lines).block(block), popup_area);
}
