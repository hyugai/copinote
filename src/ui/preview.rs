use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Focus};

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let focused = app.focus == Focus::Preview;
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let title = if focused {
        " Live Preview (Focused) "
    } else {
        " Live Preview "
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    let styled = render_markdown_text(&app.preview_text);
    let paragraph = Paragraph::new(styled)
        .block(block)
        .wrap(Wrap { trim: false })
        .scroll((app.preview_scroll.min(u16::MAX as usize) as u16, 0));

    frame.render_widget(paragraph, area);
}

/// Converts preview text (Markdown headings, bullets, `code`, **bold**) into styled Ratatui `Text`.
pub fn render_markdown_text(raw: &str) -> Text<'static> {
    let lines: Vec<Line<'static>> = raw.lines().map(style_markdown_line).collect();
    Text::from(lines)
}

fn style_markdown_line(line: &str) -> Line<'static> {
    let trimmed = line.trim_start();
    if let Some(h) = trimmed.strip_prefix("### ") {
        return Line::from(Span::styled(
            h.to_owned(),
            Style::default()
                .fg(Color::LightBlue)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(h) = trimmed.strip_prefix("## ") {
        return Line::from(Span::styled(
            h.to_owned(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(h) = trimmed.strip_prefix("# ") {
        return Line::from(Span::styled(
            h.to_owned(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
        let indent_len = line.len() - trimmed.len();
        let mut spans = vec![
            Span::raw(" ".repeat(indent_len)),
            Span::styled("• ", Style::default().fg(Color::Yellow)),
        ];
        spans.extend(parse_inline_spans(rest));
        return Line::from(spans);
    }

    Line::from(parse_inline_spans(line))
}

fn parse_inline_spans(input: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = input;

    while !rest.is_empty() {
        let next_code = rest.find('`');
        let next_bold = rest.find("**");

        match (next_code, next_bold) {
            (Some(ci), Some(bi)) if ci < bi => {
                if ci > 0 {
                    spans.push(Span::raw(rest[..ci].to_owned()));
                }
                let after = &rest[ci + 1..];
                if let Some(end) = after.find('`') {
                    spans.push(Span::styled(
                        after[..end].to_owned(),
                        Style::default().fg(Color::LightCyan),
                    ));
                    rest = &after[end + 1..];
                } else {
                    spans.push(Span::raw(rest[ci..].to_owned()));
                    break;
                }
            }
            (_, Some(bi)) => {
                if bi > 0 {
                    spans.push(Span::raw(rest[..bi].to_owned()));
                }
                let after = &rest[bi + 2..];
                if let Some(end) = after.find("**") {
                    spans.push(Span::styled(
                        after[..end].to_owned(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ));
                    rest = &after[end + 2..];
                } else {
                    spans.push(Span::raw(rest[bi..].to_owned()));
                    break;
                }
            }
            (Some(ci), None) => {
                if ci > 0 {
                    spans.push(Span::raw(rest[..ci].to_owned()));
                }
                let after = &rest[ci + 1..];
                if let Some(end) = after.find('`') {
                    spans.push(Span::styled(
                        after[..end].to_owned(),
                        Style::default().fg(Color::LightCyan),
                    ));
                    rest = &after[end + 1..];
                } else {
                    spans.push(Span::raw(rest[ci..].to_owned()));
                    break;
                }
            }
            (None, None) => {
                spans.push(Span::raw(rest.to_owned()));
                break;
            }
        }
    }

    spans
}
