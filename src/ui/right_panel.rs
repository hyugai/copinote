use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Focus, RightPanelView};
use crate::ui::{editor, pdf_view};

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match &app.right_panel {
        RightPanelView::OpenDom { .. } => {
            pdf_view::render(frame, area, app);
            return;
        }
        RightPanelView::Edit => {
            if let Some(active_editor) = app.active_editor.clone() {
                editor::render(frame, area, app, &active_editor);
                return;
            }
        }
        RightPanelView::Welcome => {}
    }

    let focused = app.focus == Focus::RightPanel;
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };

    let body = "Copinote\n\n\
         Commands:\n  \
           /project <name>   Create a project\n  \
           /pdf [start-dir]  Open external file explorer to pick a PDF\n  \
           /open [pdf-path]  Open PDF in read-only view\n  \
           /edit             Edit selected entity in right panel\n  \
           /chapter <title>  Add a chapter to selected DOM\n  \
           /del              Delete selected entity (or active underline)\n  \
           /w                Save active editor\n  \
           /help             Show keybindings\n  \
           /q                Quit\n\n\
         Press / to enter Command mode.";

    let block = Block::default()
        .title(" Panel ")
        .borders(Borders::ALL)
        .border_style(border_style);

    let paragraph = Paragraph::new(body)
        .block(block)
        .wrap(Wrap { trim: false })
        .scroll((app.right_scroll.min(u16::MAX as usize) as u16, 0));

    frame.render_widget(paragraph, area);
}
