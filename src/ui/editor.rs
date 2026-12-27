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

fn parse_inline_markdown(input: &str, base: Style) -> Vec<(String, Style)> {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut buf = String::new();
    let mut out = Vec::new();

    let flush = |buf: &mut String, out: &mut Vec<(String, Style)>, style: Style| {
        if !buf.is_empty() {
            out.push((std::mem::take(buf), style));
        }
    };

    while i < len {
        // Inline code: `code`
        if chars[i] == '`'
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '`')
            && rel_end > 0
        {
            flush(&mut buf, &mut out, base);
            let code: String = chars[i + 1..i + 1 + rel_end].iter().collect();
            out.push((code, base.fg(Color::Yellow)));
            i += rel_end + 2;
            continue;
        }
        // Bold: **text**
        if chars[i] == '*'
            && i + 1 < len
            && chars[i + 1] == '*'
            && let Some(rel_end) = chars[i + 2..]
                .windows(2)
                .position(|w| w[0] == '*' && w[1] == '*')
            && rel_end > 0
        {
            flush(&mut buf, &mut out, base);
            let bold_text: String = chars[i + 2..i + 2 + rel_end].iter().collect();
            out.push((bold_text, base.add_modifier(Modifier::BOLD)));
            i += rel_end + 4;
            continue;
        }
        // Italic: *text*
        if chars[i] == '*'
            && i + 1 < len
            && !chars[i + 1].is_whitespace()
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '*')
            && rel_end > 0
        {
            flush(&mut buf, &mut out, base);
            let italic_text: String = chars[i + 1..i + 1 + rel_end].iter().collect();
            out.push((italic_text, base.add_modifier(Modifier::ITALIC)));
            i += rel_end + 2;
            continue;
        }
        // Link: [label](url)
        if chars[i] == '['
            && let Some(close_bracket) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let after_bracket = i + 1 + close_bracket + 1;
            if after_bracket < len
                && chars[after_bracket] == '('
                && let Some(close_paren) = chars[after_bracket + 1..].iter().position(|&c| c == ')')
            {
                flush(&mut buf, &mut out, base);
                let label: String = chars[i + 1..i + 1 + close_bracket].iter().collect();
                out.push((
                    label,
                    base.fg(Color::Cyan).add_modifier(Modifier::UNDERLINED),
                ));
                i = after_bracket + 1 + close_paren + 1;
                continue;
            }
        }
        buf.push(chars[i]);
        i += 1;
    }
    flush(&mut buf, &mut out, base);
    if out.is_empty() {
        out.push((String::new(), base));
    }
    out
}

fn render_markdown_line_runs(text: &str, max_width: usize) -> Vec<(String, Style)> {
    let trimmed = text.trim();
    if trimmed.len() >= 3
        && (trimmed.chars().all(|c| c == '-')
            || trimmed.chars().all(|c| c == '*')
            || trimmed.chars().all(|c| c == '_'))
    {
        return vec![("─".repeat(max_width.max(1)), Style::default().fg(Color::DarkGray))];
    }

    // Headings (# .. ######)
    let hashes = text.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && text.as_bytes().get(hashes) == Some(&b' ') {
        let content = &text[hashes + 1..];
        let color = match hashes {
            1 => Color::Cyan,
            2 => Color::Yellow,
            3 => Color::Green,
            _ => Color::Magenta,
        };
        let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
        return parse_inline_markdown(content, style);
    }

    // Blockquotes (> ...)
    if let Some(rest) = text.strip_prefix("> ") {
        let mut runs = vec![("│ ".to_owned(), Style::default().fg(Color::Cyan))];
        runs.extend(parse_inline_markdown(
            rest,
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::ITALIC),
        ));
        return runs;
    }
    if text == ">" {
        return vec![("│".to_owned(), Style::default().fg(Color::Cyan))];
    }

    // Bullet lists (- item / * item)
    let indent_len = text.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
    let indent = &text[..indent_len];
    let after_indent = &text[indent_len..];
    if let Some(rest) = after_indent
        .strip_prefix("- ")
        .or_else(|| after_indent.strip_prefix("* "))
    {
        let mut runs = vec![(
            format!("{indent}• "),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )];
        runs.extend(parse_inline_markdown(rest, Style::default().fg(Color::White)));
        return runs;
    }

    parse_inline_markdown(text, Style::default().fg(Color::White))
}

fn wrap_styled_runs(runs: Vec<(String, Style)>, max_width: usize) -> Vec<Vec<(String, Style)>> {
    let width = max_width.max(1);
    let mut flat: Vec<(char, Style)> = Vec::new();
    for (seg, style) in runs {
        for ch in seg.chars() {
            flat.push((ch, style));
        }
    }
    let total = flat.len();
    if total == 0 {
        return vec![Vec::new()];
    }

    let mut lines: Vec<Vec<(String, Style)>> = Vec::new();
    let mut start = 0usize;
    while start < total {
        let mut col_w = 0usize;
        let mut end = start;
        let mut last_ws_after = None;
        while end < total {
            let cw = char_display_width(flat[end].0);
            if end > start && col_w + cw > width {
                break;
            }
            col_w += cw;
            if flat[end].0.is_whitespace() {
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
        let mut line_runs: Vec<(String, Style)> = Vec::new();
        for &(ch, style) in &flat[start..end] {
            if let Some((last_s, last_st)) = line_runs.last_mut()
                && *last_st == style
            {
                last_s.push(ch);
            } else {
                line_runs.push((ch.to_string(), style));
            }
        }
        lines.push(line_runs);
        start = end;
    }
    lines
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
        if is_live_note {
            let md_runs = render_markdown_line_runs(text, content_width);
            let wrapped = wrap_styled_runs(md_runs, content_width);
            for (c_idx, chunk_runs) in wrapped.into_iter().enumerate() {
                if idx == editor.row {
                    if c_idx == 0 {
                        cursor_vrow = visual_lines.len();
                    }
                    current_line_end_vrow = visual_lines.len();
                }
                let mut spans = if c_idx == 0 {
                    vec![Span::styled(gutter.text.clone(), g_style)]
                } else {
                    vec![Span::styled(blank_gutter.clone(), g_style)]
                };
                let mut line_w = 0usize;
                for (s, mut st) in chunk_runs {
                    if highlight_live_line {
                        st = st.bg(Color::DarkGray);
                    }
                    line_w += Span::raw(s.as_str()).width();
                    spans.push(Span::styled(s, st));
                }
                if highlight_live_line {
                    let pad = content_width.saturating_sub(line_w);
                    if pad > 0 {
                        spans.push(Span::styled(
                            " ".repeat(pad),
                            Style::default().bg(Color::DarkGray),
                        ));
                    }
                }
                visual_lines.push(Line::from(spans));
            }
            continue;
        }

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
