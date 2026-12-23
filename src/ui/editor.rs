use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Focus, format_gutter_cell};
use crate::editor::{ChapterEditor, DomEditor, EditorVisualKind, ProjectEditor, RightEditor};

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
        RightEditor::Chapter(ch) | RightEditor::Note(ch) => {
            render_chapter_editor(frame, area, border_style, ch, focused, false)
        }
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
        let value_style = Style::default().fg(Color::White);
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
            "Tab/Up/Down: field | Esc: browser (:w/:q/:wq)",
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
        "Tab: title/chapters | :w save  :q close  :wq save & close",
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn char_display_width(ch: char) -> usize {
    let mut buf = [0u8; 4];
    Span::raw(&*ch.encode_utf8(&mut buf)).width()
}

fn wrap_line_ranges(text: &str, max_width: usize) -> Vec<(usize, usize)> {
    let width = max_width.max(1);
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    if total == 0 {
        return vec![(0, 0)];
    }

    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < total {
        let mut col_w = 0usize;
        let mut end = start;
        let mut last_ws_after = None;
        while end < total {
            let cw = char_display_width(chars[end]);
            if end > start && col_w + cw > width {
                break;
            }
            col_w += cw;
            if chars[end].is_whitespace() {
                last_ws_after = Some(end + 1);
            }
            end += 1;
        }
        if end < total
            && let Some(ws) = last_ws_after
            && ws > start
        {
            end = ws;
        }
        ranges.push((start, end));
        start = end;
    }
    ranges
}

pub fn render_chapter_editor(
    frame: &mut Frame,
    area: Rect,
    border_style: Style,
    editor: &ChapterEditor,
    focused: bool,
    is_live_note: bool,
) {
    let submode = if is_live_note {
        "NORMAL"
    } else if editor.insert_mode {
        "VIM INSERT"
    } else if let Some(vis) = &editor.visual {
        match vis.kind {
            EditorVisualKind::Char => "VIM VISUAL",
            EditorVisualKind::Block => "VIM V-BLOCK",
        }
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
    let gutter_width = format_gutter_cell(0, editor.row, total).text.len();
    let blank_gutter = " ".repeat(gutter_width);
    let content_width = (sections[0].width as usize).saturating_sub(gutter_width).max(1);

    let mut visual_lines: Vec<Line> = Vec::new();
    let mut cursor_vrow = 0usize;
    let mut cursor_vcol = 0usize;
    let mut current_line_end_vrow = 0usize;

    for (idx, text) in editor.lines.iter().enumerate() {
        let gutter = format_gutter_cell(idx, editor.row, total);
        let g_style = if gutter.is_current {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let highlight_live_line = is_live_note && gutter.is_current;
        let t_style = if highlight_live_line {
            Style::default().bg(Color::DarkGray).fg(Color::White)
        } else {
            Style::default().fg(Color::White)
        };
        let sel_style = Style::default().bg(Color::Blue).fg(Color::White);
        let search_style = Style::default().bg(Color::Yellow).fg(Color::Black);
        let active_query = if is_live_note {
            ""
        } else {
            editor
                .search_input
                .as_ref()
                .map(|(q, _)| q.as_str())
                .unwrap_or(editor.search_query.as_str())
        };
        let search_matches = ChapterEditor::search_matches_in_line(text, active_query);
        let vis_span = if is_live_note {
            None
        } else {
            editor.visual_span_for_row(idx)
        };
        let chunks = wrap_line_ranges(text, content_width);
        let chunk_count = chunks.len();

        for (c_idx, (cs, ce)) in chunks.into_iter().enumerate() {
            let cb_start = ChapterEditor::byte_index(text, cs);
            let cb_end = ChapterEditor::byte_index(text, ce);
            let chunk_text = &text[cb_start..cb_end];

            if idx == editor.row {
                current_line_end_vrow = visual_lines.len();
                if (editor.col >= cs && editor.col < ce)
                    || (c_idx + 1 == chunk_count && editor.col >= cs)
                {
                    cursor_vrow = visual_lines.len();
                    let before_cb = ChapterEditor::byte_index(text, editor.col.min(ce));
                    cursor_vcol = Span::raw(&text[cb_start..before_cb])
                        .width()
                        .min(content_width.saturating_sub(1));
                }
            }

            let mut spans = if c_idx == 0 {
                vec![Span::styled(gutter.text.clone(), g_style)]
            } else {
                vec![Span::styled(blank_gutter.clone(), g_style)]
            };

            if chunk_text.is_empty() && c_idx == 0 && vis_span.is_some() {
                spans.push(Span::styled(" ", sel_style));
            } else if vis_span.is_none() && search_matches.is_empty() {
                let text_out = if highlight_live_line {
                    let chunk_w = Span::raw(chunk_text).width();
                    let pad = content_width.saturating_sub(chunk_w);
                    format!("{chunk_text}{}", " ".repeat(pad))
                } else {
                    chunk_text.to_owned()
                };
                spans.push(Span::styled(text_out, t_style));
            } else {
                // Render chunk runs grouped by style (Visual > Search match > normal).
                let mut run_start = cs;
                let mut run_style = t_style;
                let mut col = cs;
                while col < ce {
                    let in_vis = vis_span.is_some_and(|(vs, ve)| col >= vs && col < ve);
                    let in_search = !in_vis
                        && search_matches.iter().any(|&(ms, me)| col >= ms && col < me);
                    let style = if in_vis {
                        sel_style
                    } else if in_search {
                        search_style
                    } else {
                        t_style
                    };
                    if col == cs {
                        run_style = style;
                    } else if style != run_style {
                        let b0 = ChapterEditor::byte_index(text, run_start);
                        let b1 = ChapterEditor::byte_index(text, col);
                        spans.push(Span::styled(text[b0..b1].to_owned(), run_style));
                        run_start = col;
                        run_style = style;
                    }
                    col += 1;
                }
                if run_start < ce {
                    let b0 = ChapterEditor::byte_index(text, run_start);
                    let b1 = ChapterEditor::byte_index(text, ce);
                    spans.push(Span::styled(text[b0..b1].to_owned(), run_style));
                }
            }

            visual_lines.push(Line::from(spans));
        }
    }

    let target_end = cursor_vrow.max(current_line_end_vrow);
    let scroll_offset = if target_end >= visible_height && visible_height > 0 {
        (target_end + 1 - visible_height).min(cursor_vrow)
    } else {
        0
    };
    let rendered_lines: Vec<Line> = visual_lines
        .into_iter()
        .skip(scroll_offset)
        .take(visible_height)
        .collect();

    frame.render_widget(Paragraph::new(rendered_lines), sections[0]);

    if let Some((q, forward)) = editor.search_input.as_ref().filter(|_| !is_live_note) {
        let label = if *forward {
            format!("Search forward: {q}")
        } else {
            format!("Search backward: {q}")
        };
        frame.render_widget(
            Paragraph::new(label.as_str()).style(Style::default().fg(Color::Yellow)),
            sections[1],
        );
        if focused {
            let x = sections[1]
                .x
                .saturating_add(label.chars().count() as u16)
                .min(sections[1].right().saturating_sub(1));
            frame.set_cursor_position((x, sections[1].y));
        }
        return;
    }

    let hint = if is_live_note {
        "j/k: scroll | Tab: panel | /: cmd"
    } else if editor.insert_mode {
        "VIM INSERT | Esc: Vim normal"
    } else if editor.visual.is_some() {
        "VISUAL | h/j/k/l 0/$ gg/G | y: yank | d/x: delete | o: swap | Esc: normal"
    } else if !editor.search_query.is_empty() {
        "f/F: search | n/N: next/prev | /: global | Esc: clear | :w :q"
    } else {
        "h/j/k/l, w/b | f/F: find | /: global | dd/dw/D/x: del | i/a/o: ins | :w :q"
    };
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(Color::DarkGray)),
        sections[1],
    );

    if focused && !is_live_note {
        let screen_y = sections[0]
            .y
            .saturating_add(cursor_vrow.saturating_sub(scroll_offset) as u16);
        let screen_x = sections[0]
            .x
            .saturating_add(gutter_width as u16)
            .saturating_add(cursor_vcol as u16)
            .min(sections[0].right().saturating_sub(1));
        if screen_y < sections[0].bottom() {
            frame.set_cursor_position((screen_x, screen_y));
        }
    }
}
