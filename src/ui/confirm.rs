use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

pub fn render_quit_confirm(frame: &mut Frame) {
    let area = centered_rect(58, 22, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Unsaved Changes ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD));

    let text = "You have unsaved changes in the right-panel editor.\n\nPress s to save & quit, y to discard & quit, or n / Esc to cancel.";
    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

pub fn render_help_popup(frame: &mut Frame) {
    let area = centered_rect(66, 66, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Help — Keybindings & Commands ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let text = "\
Normal Mode:\n  \
  j / k         Move down / up (scroll inside PDF)\n  \
  <n>j / <n>k   Count-prefixed movement\n  \
  Up / Down     Prev / next page (PDF viewer)\n  \
  w / b         Next / prev word (note editor & PDF annotate)\n  \
  gg / G        Jump to top / bottom\n  \
  +/- / t       Zoom / text (PDF viewer)\n  \
  l / Right     Expand node\n  \
  Enter         Expand node or open chapter in PDF\n  \
  h             Collapse node or jump to parent\n  \
  yy / p / dd   Copy / paste / delete item (Browser)\n  \
  v / Ctrl+q    Visual / Visual-Block (y: copy, p: paste, d/x: delete, o: swap)\n  \
  ff            Fuzzy search (adapts to browser / note / pdf)\n  \
  Tab           Cycle focus between visible panels\n  \
  /                 Enter Command mode\n  \
  :                 Ex command (:w, :q, :q!, :wq)\n  \
  q                 Quit (from Browser)\n  \
  Esc               Clear pending count, close popup/panel, or cancel visual\n\n\
Commands:\n  \
  /project <name>   Create project\n  \
  /note <title>     Create note (under project, PDF, or selected note)\n  \
  /pdf [start-dir]  Pick PDF and extract outline chapters\n  \
  /open [pdf-path]  Open PDF in right panel\n  \
  /details          Show note in left panel\n  \
  /refresh          Sync & detect external underlines/highlights\n  \
  /edit             Edit selected note ($EDITOR in panel) or PDF\n  \
  /chapter <title>  Create chapter note in selected PDF\n  \
  /del              Delete selected entity (inline confirm)\n  \
  /help             Toggle this overlay\n\n\
Press Esc, q, or Enter to close.";

    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

/// Renders a compact, non-blocking top-right notification popup when a newer commit is available.
pub fn render_update_notice(frame: &mut Frame, notice: &crate::update::UpdateNotice) {
    let screen = frame.area();
    let width = 48u16.min(screen.width.saturating_sub(2));
    let height = 5u16.min(screen.height);
    if width < 20 || height < 4 {
        return;
    }
    let area = Rect::new(
        screen.right().saturating_sub(width + 1),
        screen.y.saturating_add(1),
        width,
        height,
    );
    frame.render_widget(Clear, area);

    let plural = if notice.behind_count == 1 {
        "commit"
    } else {
        "commits"
    };
    let summary = if notice.latest_commit.is_empty() {
        format!("{} new {plural} available.", notice.behind_count)
    } else {
        format!(
            "{} new {plural}: {}",
            notice.behind_count, notice.latest_commit
        )
    };
    let text = format!("{summary}\nRun: copinote update  (Esc: dismiss)");
    let block = Block::default()
        .title(" Update Available ")
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );
    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: true });
    frame.render_widget(paragraph, area);
}
