use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::{App, RightPanelView};
use crate::ui::{editor, pdf_view};

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match &app.right_panel {
        RightPanelView::Hidden => {}
        RightPanelView::OpenDom { .. } => {
            pdf_view::render(frame, area, app);
        }
        RightPanelView::Edit => {
            if let Some(pty) = app.pty_editor.as_mut() {
                pty.render(frame, area, app.focus == crate::app::Focus::RightPanel);
            } else if let Some(active_editor) = app.active_editor.clone() {
                editor::render(frame, area, app, &active_editor);
            }
        }
    }
}
