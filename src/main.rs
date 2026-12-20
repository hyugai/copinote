use std::env;
use std::io;
use std::panic;
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::Picker;

use copinote::app::App;
use copinote::config::Config;
use copinote::storage::Repository;
use copinote::ui;

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

fn main() -> anyhow::Result<()> {
    let cwd = env::current_dir()?;
    let config = Config::discover_from(cwd);
    let repo = Repository::init(config)?;
    let mut app = App::new(repo)?;

    let prev_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::from_fontsize((8, 16)));
    app.set_picker(picker);

    let run_result = (|| -> anyhow::Result<()> {
        loop {
            terminal.draw(|frame| ui::render(frame, &mut app))?;

            if app.should_quit {
                break;
            }

            if event::poll(Duration::from_millis(200))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                app.handle_key_event(key);
            }
        }
        Ok(())
    })();

    restore_terminal();
    terminal.show_cursor()?;
    run_result
}
