use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui_image::StatefulImage;

use crate::app::{App, Focus};

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.focus == Focus::RightPanel;
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let (title, status_line, has_image) = match &app.pdf_viewer {
        Some(viewer) => {
            let mode_tag = if viewer.annotate.active {
                "EDIT [PDF Annotate]"
            } else {
                "Read-only"
            };
            let scanned_tag = if viewer.current_page_is_scanned() {
                " [scanned/no text]"
            } else {
                ""
            };
            let title = format!(
                " {} — Page {}/{} ({mode_tag}){scanned_tag} ",
                viewer.dom_title, viewer.current_page, viewer.page_count
            );
            let footer = if let Some(err) = &viewer.last_error {
                format!("PDF render error: {err}")
            } else if viewer.annotate.active {
                let quote = viewer.selected_quote_preview();
                let vis = if viewer.annotate.visual_anchor.is_some() {
                    "VIS"
                } else {
                    "CUR"
                };
                format!(
                    "[{vis}] \"{quote}\" | h/j/k/l: span | v: range | u: underline | c: cite | PgDn/PgUp: page"
                )
            } else {
                format!(
                    "DPI: {} | j/k or PgDn/PgUp: page | gg/G: first/last | Underlines: {} | /edit: annotate",
                    viewer.dpi, viewer.page_underline_count
                )
            };
            (title, footer, viewer.protocol.is_some())
        }
        None => (
            " PDF View (Read-only) ".to_owned(),
            "No PDF loaded.".to_owned(),
            false,
        ),
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    if has_image {
        if let Some(viewer) = app.pdf_viewer.as_mut()
            && let Some(protocol) = viewer.protocol.as_mut()
        {
            let image_widget = StatefulImage::default();
            frame.render_stateful_widget(image_widget, sections[0], protocol);
        }
    } else {
        let placeholder = Paragraph::new(
            "Unable to display rendered PDF page.\nCheck that Poppler tools (pdfinfo, pdftoppm, pdftotext) are installed.",
        )
        .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(placeholder, sections[0]);
    }

    let info_style = if app
        .pdf_viewer
        .as_ref()
        .is_some_and(|v| v.last_error.is_some())
    {
        Style::default().fg(Color::LightRed)
    } else if app
        .pdf_viewer
        .as_ref()
        .is_some_and(|v| v.annotate.active)
    {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    frame.render_widget(Paragraph::new(status_line).style(info_style), sections[1]);
}
