use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui_image::Image;
use ratatui_image::picker::ProtocolType;

use crate::app::{App, Focus, PdfDisplayMode, PdfViewMode, RenderedPageImage};
use crate::pdf::sixel::FastSixelWidget;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.focus == Focus::RightPanel;
    let proto_label = app.protocol_label();
    let (font_w, font_h) = app.picker_font_size();
    let tmux_mode = if app.tmux_passthrough() {
        "pass"
    } else {
        "raw"
    };
    let is_halfblocks = app.picker_protocol() == ProtocolType::Halfblocks;
    let annotating = app
        .pdf_viewer
        .as_ref()
        .is_some_and(|v| v.annotate.active);
    let border_style = if !focused {
        Style::default().fg(Color::DarkGray)
    } else if annotating {
        Style::default().fg(Color::Magenta)
    } else {
        Style::default().fg(Color::Cyan)
    };

    let (title, status_line, display_mode, has_error, has_image) = match &app.pdf_viewer {
        Some(viewer) => {
            let mode_tag = if viewer.annotate.active {
                "ANNOTATE"
            } else if viewer.display_mode == PdfDisplayMode::Text {
                "TEXT"
            } else {
                "READ-ONLY"
            };
            let scanned_tag = if viewer.current_page_is_scanned() {
                " [scanned/no text]"
            } else {
                ""
            };
            let loading_tag = if viewer.loading_page {
                " [loading]"
            } else {
                ""
            };
            let title = format!(
                " {} — Page {}/{} [{mode_tag}]{scanned_tag}{loading_tag} ",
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
            } else if viewer.display_mode == PdfDisplayMode::Text {
                if is_halfblocks {
                    "Text (Halfblocks) | t: image | COPINOTE_IMAGE_PROTOCOL=sixel".to_owned()
                } else {
                    format!("Text [{proto_label}] | j/k:scroll [/]:page t:image /edit:ul")
                }
            } else {
                let view_label = match viewer.view_mode {
                    PdfViewMode::FitWidth => format!("Fit-Width {}%", viewer.zoom_pct),
                    PdfViewMode::FitPage => "Fit-Page".to_owned(),
                };
                if is_halfblocks {
                    "Halfblocks (low-res) | t: text | COPINOTE_IMAGE_PROTOCOL=sixel".to_owned()
                } else {
                    format!(
                        "Proto: {proto_label} {font_w}x{font_h} {tmux_mode} | {view_label} | w:fit z:full +/-:zoom t:text"
                    )
                }
            };
            (
                title,
                footer,
                viewer.display_mode,
                viewer.last_error.is_some(),
                viewer.protocol.is_some() || viewer.composited_image.is_some(),
            )
        }
        None => (
            " PDF View [READ-ONLY] ".to_owned(),
            "No PDF loaded.".to_owned(),
            PdfDisplayMode::Image,
            false,
            false,
        ),
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    if display_mode == PdfDisplayMode::Text {
        render_text_page(frame, sections[0], app);
    } else if has_image {
        app.update_pdf_viewport_protocol(sections[0].width, sections[0].height);
        if let Some(viewer) = app.pdf_viewer.as_mut()
            && let Some(rendered) = viewer.protocol.as_mut()
        {
            match rendered {
                RenderedPageImage::FastSixel(sixel) => {
                    frame.render_widget(FastSixelWidget::new(sixel), sections[0]);
                }
                RenderedPageImage::Protocol(protocol) => {
                    frame.render_widget(Image::new(protocol), sections[0]);
                }
            }
        }
    } else {
        let placeholder = Paragraph::new(
            "Unable to display rendered PDF page.\nCheck that Poppler tools (pdfinfo, pdftoppm, pdftotext) are installed.",
        )
        .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(placeholder, sections[0]);
    }

    let info_style = if has_error {
        Style::default().fg(Color::Red)
    } else if annotating || is_halfblocks {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    frame.render_widget(Paragraph::new(status_line).style(info_style), sections[1]);
}

fn render_text_page(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some(viewer) = app.pdf_viewer.as_mut() else {
        return;
    };
    let lines = viewer.page_text_lines();
    let text = if lines.is_empty() {
        Text::from(Line::from(Span::styled(
            "No extractable text on this page (scanned/image-only). Press t for image view.",
            Style::default().fg(Color::DarkGray),
        )))
    } else {
        Text::from(
            lines
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(Color::White))))
                .collect::<Vec<_>>(),
        )
    };

    let wrap_w = area.width.max(1) as usize;
    let total_rows: usize = text
        .lines
        .iter()
        .map(|l| l.width().div_ceil(wrap_w).max(1))
        .sum();
    let max_scroll = total_rows.saturating_sub(area.height as usize);
    viewer.max_text_scroll = max_scroll;
    viewer.text_scroll = viewer.text_scroll.min(max_scroll);

    let paragraph = Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .scroll((viewer.text_scroll.min(u16::MAX as usize) as u16, 0));
    frame.render_widget(paragraph, area);
}
