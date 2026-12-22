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
const ICON_PDF: &str = "\u{f1c1}";
const ICON_CHAPTER: &str = "\u{f15c}";
const ICON_NOTE: &str = "\u{f249}";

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
        EntityRef::Pdf { .. } => (ICON_PDF, Color::Magenta),
        EntityRef::Chapter { .. } => (ICON_CHAPTER, Color::Gray),
    }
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
    let title = if app.browser_locked {
        " Browser (Locked) "
    } else if !active {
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

        let indent = "  ".repeat(node.depth);
        let (icon, base_color) = entity_icon_and_color(node);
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
            Span::styled(format!("{icon} "), icon_style),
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
