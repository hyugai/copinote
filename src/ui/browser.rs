use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use crate::app::{App, BrowserNode, EntityRef, Focus, Mode, format_gutter_cell};

const ICON_FOLDER_OPEN: &str = "\u{f115}";
const ICON_FOLDER_CLOSED: &str = "\u{f07b}";
const ICON_FOLDER_EMPTY: &str = "\u{f114}";
const ICON_DOM: &str = "\u{f02d}";
const ICON_PDF_OPEN: &str = "\u{ede2}";
const ICON_PDF_CLOSED: &str = "\u{f02d}";
const ICON_CHAPTER: &str = "\u{f069f}";
const ICON_SECTION: &str = "\u{f097}";
const ICON_SECTION_WITH_CHILDREN: &str = "\u{f02e}";
const ICON_SUBSECTION: &str = "\u{f060d}";
const ICON_NOTE: &str = "\u{f249}";

fn chapter_level(rel_path: &str) -> usize {
    rel_path
        .strip_prefix("chapters/")
        .unwrap_or(rel_path)
        .matches('/')
        .count()
}

fn entity_icon_and_color(node: &BrowserNode) -> (&'static str, Color) {
    match &node.entity {
        EntityRef::Project { .. } => {
            let icon = if !node.expandable {
                ICON_FOLDER_EMPTY
            } else if node.expanded {
                ICON_FOLDER_OPEN
            } else {
                ICON_FOLDER_CLOSED
            };
            (icon, Color::Blue)
        }
        EntityRef::Note { .. } => {
            let icon = if node.expandable {
                if node.expanded {
                    ICON_FOLDER_OPEN
                } else {
                    ICON_FOLDER_CLOSED
                }
            } else {
                ICON_NOTE
            };
            (icon, Color::Cyan)
        }
        EntityRef::Dom { .. } => (ICON_DOM, Color::Yellow),
        EntityRef::Pdf { .. } => {
            let icon = if node.expanded {
                ICON_PDF_OPEN
            } else {
                ICON_PDF_CLOSED
            };
            (icon, Color::Magenta)
        }
        EntityRef::Chapter { rel_path, .. } => {
            let icon = match chapter_level(rel_path) {
                0 => ICON_CHAPTER,
                1 if node.expandable => ICON_SECTION_WITH_CHILDREN,
                1 => ICON_SECTION,
                _ => ICON_SUBSECTION,
            };
            (icon, Color::Gray)
        }
    }
}

fn format_tree_prefix(node: &BrowserNode) -> (String, String, Color) {
    let indent = "  ".repeat(node.depth);
    let (icon, base_color) = entity_icon_and_color(node);
    // Use two spaces after Nerd Font icons so wide PUA glyphs never crowd or shift labels.
    (indent, format!("{icon}  "), base_color)
}

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let active = app.focus == Focus::Browser
        && matches!(
            app.mode,
            Mode::Normal | Mode::FuzzySearch | Mode::Visual | Mode::VisualBlock
        );
    let border_style = if !active {
        Style::default().fg(Color::DarkGray)
    } else if matches!(app.mode, Mode::Visual | Mode::VisualBlock) {
        Style::default().fg(Color::LightMagenta)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let title = if !active {
        " Browser "
    } else {
        match app.mode {
            Mode::Visual => " Browser (Visual) ",
            Mode::VisualBlock => " Browser (V-Block) ",
            _ => " Browser (Normal) ",
        }
    };
    let visual_range = app.browser_visual_range();

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if app.nodes.is_empty() {
        let empty = Paragraph::new(Line::from(Span::styled(
            "  No projects yet. Press / then type: /project <name>",
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(empty, inner);
        return;
    }

    let total = app.nodes.len();
    let sample_gutter = format_gutter_cell(0, app.cursor, total);
    let gutter_width = sample_gutter.text.len().min(inner.width as usize) as u16;
    let [gutter_area, tree_area] = Layout::horizontal([
        Constraint::Length(gutter_width),
        Constraint::Min(0),
    ])
    .areas(inner);

    let selected_text_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    let mut gutter_items: Vec<ListItem> = Vec::with_capacity(total);
    let mut tree_items: Vec<ListItem> = Vec::with_capacity(total);

    for (idx, node) in app.nodes.iter().enumerate() {
        let gutter = format_gutter_cell(idx, app.cursor, total);
        let gutter_style = if gutter.is_current {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        gutter_items.push(ListItem::new(Line::from(Span::styled(
            gutter.text,
            gutter_style,
        ))));

        let (indent, icon_cell, base_color) = format_tree_prefix(node);
        let label = match &node.entity {
            EntityRef::Project { name, .. } => name.as_str(),
            EntityRef::Note { display_name, .. } => display_name.as_str(),
            EntityRef::Dom { title, .. } => title.as_str(),
            EntityRef::Pdf { filename, .. } => filename.as_str(),
            EntityRef::Chapter { display_name, .. } => display_name.as_str(),
        };

        let in_visual = visual_range.is_some_and(|(s, e)| idx >= s && idx <= e);
        let (icon_style, name_style) = if in_visual {
            let vstyle = Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD);
            (vstyle, vstyle)
        } else if gutter.is_current {
            (selected_text_style, selected_text_style)
        } else {
            (
                Style::default().fg(base_color),
                Style::default().fg(Color::Gray),
            )
        };

        let item = ListItem::new(Line::from(vec![
            Span::raw(indent),
            Span::styled(icon_cell, icon_style),
            Span::styled(label, name_style),
        ]));
        tree_items.push(if in_visual {
            item.style(Style::default().bg(Color::Blue))
        } else {
            item
        });
    }

    let mut list_state = ListState::default();
    list_state.select(Some(app.cursor));

    let highlight_style = if visual_range.is_some() {
        Style::default()
            .bg(Color::Blue)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    };
    let tree_list = List::new(tree_items).highlight_style(highlight_style);
    frame.render_stateful_widget(tree_list, tree_area, &mut list_state);

    let mut gutter_state = list_state;
    let gutter_list = List::new(gutter_items);
    frame.render_stateful_widget(gutter_list, gutter_area, &mut gutter_state);
}

/// Renders the floating fuzzy-finding chapter Browser popup in Focus Mode
/// containing only the open PDF's chapter notes.
pub fn render_floating(frame: &mut Frame, area: Rect, app: &App) {
    use ratatui::widgets::Clear;

    let (pdf_title, nodes) = app.floating_pdf_chapter_nodes();
    let width = (area.width.saturating_mul(92) / 100)
        .max(28)
        .min(area.width.saturating_sub(2).max(1));
    let max_h = area.height.saturating_sub(4).max(6);
    let desired_h = (nodes.len() as u16).saturating_add(4).max(6);
    let height = desired_h.min(max_h);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let popup_area = Rect::new(x, y, width, height);

    frame.render_widget(Clear, popup_area);

    let count_suffix = if app.floating_query.is_empty() {
        format!("({})", nodes.len())
    } else if nodes.is_empty() {
        "(0/0)".to_owned()
    } else {
        let cur = app.floating_cursor.min(nodes.len() - 1) + 1;
        format!("({cur}/{})", nodes.len())
    };
    let title = format!(" Chapters — {pdf_title} {count_suffix} ");
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    if inner.width == 0 || inner.height < 2 {
        return;
    }

    let [input_area, sep_area, list_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);

    let input_line = if app.floating_query.is_empty() {
        Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::styled(
                "type to fuzzy-filter chapters... (Esc: close)",
                Style::default().fg(Color::DarkGray),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::styled(app.floating_query.as_str(), Style::default().fg(Color::White)),
        ])
    };
    frame.render_widget(Paragraph::new(input_line), input_area);

    let cursor_x = (input_area.x + 2 + app.floating_query.chars().count() as u16)
        .min(input_area.right().saturating_sub(1));
    frame.set_cursor_position((cursor_x, input_area.y));

    let sep = "─".repeat(sep_area.width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(sep, Style::default().fg(Color::DarkGray)))),
        sep_area,
    );

    if list_area.height == 0 {
        return;
    }

    if nodes.is_empty() {
        let msg = if app.floating_query.is_empty() {
            "  No chapter notes for this PDF yet."
        } else {
            "  No matching chapters."
        };
        let empty = Paragraph::new(Line::from(Span::styled(
            msg,
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(empty, list_area);
        return;
    }

    let total = nodes.len();
    let cursor = app.floating_cursor.min(total - 1);
    let sample_gutter = format_gutter_cell(0, cursor, total);
    let gutter_width = sample_gutter.text.len().min(list_area.width as usize) as u16;
    let [gutter_area, tree_area] = Layout::horizontal([
        Constraint::Length(gutter_width),
        Constraint::Min(0),
    ])
    .areas(list_area);

    let selected_text_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    let mut gutter_items: Vec<ListItem> = Vec::with_capacity(total);
    let mut tree_items: Vec<ListItem> = Vec::with_capacity(total);

    for (idx, node) in nodes.iter().enumerate() {
        let gutter = format_gutter_cell(idx, cursor, total);
        let gutter_style = if gutter.is_current {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        gutter_items.push(ListItem::new(Line::from(Span::styled(
            gutter.text,
            gutter_style,
        ))));

        let (indent, icon_cell, base_color) = format_tree_prefix(node);
        let label = node.entity.display_name();
        let (icon_style, name_style) = if gutter.is_current {
            (selected_text_style, selected_text_style)
        } else {
            (
                Style::default().fg(base_color),
                Style::default().fg(Color::Gray),
            )
        };
        tree_items.push(ListItem::new(Line::from(vec![
            Span::raw(indent),
            Span::styled(icon_cell, icon_style),
            Span::styled(label, name_style),
        ])));
    }

    let mut list_state = ListState::default();
    list_state.select(Some(cursor));
    let highlight_style = Style::default()
        .bg(Color::DarkGray)
        .add_modifier(Modifier::BOLD);
    frame.render_stateful_widget(
        List::new(tree_items).highlight_style(highlight_style),
        tree_area,
        &mut list_state,
    );
    let mut gutter_state = list_state;
    frame.render_stateful_widget(List::new(gutter_items), gutter_area, &mut gutter_state);
}
