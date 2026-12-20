use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Focus, format_gutter_cell};
use crate::editor::{ChapterEditor, DomEditor, ProjectEditor, RightEditor};

pub fn render(frame: &mut Frame, area: Rect, app: &App, editor: &RightEditor) {
    let focused = app.focus == Focus::RightPanel;
    let border_style = if focused {
        Style::default().fg(Color::Magenta)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    match editor {
        RightEditor::Project(proj) => render_project_editor(frame, area, border_style, proj),
        RightEditor::Dom(dom) => render_dom_editor(frame, area, border_style, dom),
        RightEditor::Chapter(ch) => render_chapter_editor(frame, area, border_style, ch, focused),
    }
}

fn render_project_editor(
    frame: &mut Frame,
    area: Rect,
    border_style: Style,
    editor: &ProjectEditor,
) {
    let dirty = if editor.dirty { "*" } else { "" };
    let display_name = if editor.name.is_empty() {
        "Project"
    } else {
        editor.name.as_str()
    };
    let block = Block::default()
        .title(format!(" {display_name}{dirty} [EDIT] "))
        .borders(Borders::ALL)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let field_line = |idx: usize, label: &str, value: &str| {
        let active = editor.active_field == idx;
        let label_style = if active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let value_style = if active {
            Style::default().bg(Color::DarkGray).fg(Color::White)
        } else {
            Style::default().fg(Color::White)
        };
        let cursor = if active { "█" } else { "" };
        Line::from(vec![
            Span::styled(format!("{label:<14}: "), label_style),
            Span::styled(format!("{value}{cursor}"), value_style),
        ])
    };

    let lines = vec![
        field_line(0, "Name", &editor.name),
        Line::raw(""),
        field_line(1, "Description", &editor.description),
        Line::raw(""),
        field_line(2, "Tags (csv)", &editor.tags),
        Line::raw(""),
        Line::from(Span::styled(
            "Slug (auto on save)",
            Style::default().fg(Color::DarkGray),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "Tab/Up/Down: field | Ctrl-s or /w: save",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_dom_editor(frame: &mut Frame, area: Rect, border_style: Style, editor: &DomEditor) {
    let dirty = if editor.dirty { "*" } else { "" };
    let display_title = if editor.title.is_empty() {
        "DOM"
    } else {
        editor.title.as_str()
    };
    let block = Block::default()
        .title(format!(" {display_title}{dirty} [EDIT] "))
        .borders(Borders::ALL)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let title_style = if editor.editing_title {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };
    let cursor = if editor.editing_title { "█" } else { "" };

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Title        : ", title_style),
            Span::raw(format!("{}{cursor}", editor.title)),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "Chapters (Tab: switch | J/K: reorder | Enter: edit chapter):",
            Style::default().fg(Color::Cyan),
        )),
    ];

    if editor.chapters.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no chapters yet — run /chapter <title>)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        let total = editor.chapters.len();
        for (idx, rel) in editor.chapters.iter().enumerate() {
            let gutter = format_gutter_cell(idx, editor.selected_chapter, total);
            let g_style = if gutter.is_current && !editor.editing_title {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let text_style = if idx == editor.selected_chapter && !editor.editing_title {
                Style::default()
                    .bg(Color::DarkGray)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            lines.push(Line::from(vec![
                Span::styled(gutter.text, g_style),
                Span::styled(rel.clone(), text_style),
            ]));
        }
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Tab: title/chapters | Ctrl-s or /w: save",
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_chapter_editor(
    frame: &mut Frame,
    area: Rect,
    border_style: Style,
    editor: &ChapterEditor,
    focused: bool,
) {
    let submode = if editor.insert_mode {
        "VIM INSERT"
    } else {
        "VIM NORMAL"
    };
    let dirty = if editor.dirty { "*" } else { "" };
    let block = Block::default()
        .title(format!(" {}{dirty} [{submode}] ", editor.rel_path))
        .borders(Borders::ALL)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let visible_height = sections[0].height as usize;
    let total = editor.lines.len();
    let scroll_offset = if editor.row >= visible_height && visible_height > 0 {
        editor.row + 1 - visible_height
    } else {
        0
    };

    let mut gutter_width = 4usize;
    let rendered_lines: Vec<Line> = editor
        .lines
        .iter()
        .enumerate()
        .skip(scroll_offset)
        .take(visible_height)
        .map(|(idx, text)| {
            let gutter = format_gutter_cell(idx, editor.row, total);
            gutter_width = gutter.text.len();
            let g_style = if gutter.is_current {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let t_style = if gutter.is_current && focused {
                Style::default().bg(Color::DarkGray).fg(Color::White)
            } else {
                Style::default().fg(Color::White)
            };
            Line::from(vec![
                Span::styled(gutter.text, g_style),
                Span::styled(text.as_str(), t_style),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(rendered_lines), sections[0]);

    let hint = if editor.insert_mode {
        "VIM INSERT | Esc: Vim normal | Ctrl-s: save"
    } else {
        "h/j/k/l, <n>j/k, gg/G | i/a/o/O: insert | Enter: follow link | Ctrl-s or /w: save"
    };
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(Color::DarkGray)),
        sections[1],
    );

    if focused {
        let screen_y = sections[0]
            .y
            .saturating_add(editor.row.saturating_sub(scroll_offset) as u16);
        let screen_x = sections[0]
            .x
            .saturating_add(gutter_width as u16)
            .saturating_add(editor.col as u16)
            .min(sections[0].right().saturating_sub(1));
        if screen_y < sections[0].bottom() {
            frame.set_cursor_position((screen_x, screen_y));
        }
    }
}
