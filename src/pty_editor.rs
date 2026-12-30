use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders};

use crate::app::ExternalEditRequest;

/// Embedded PTY terminal running `$EDITOR` (default `vim`) inside a Ratatui panel.
/// Uses `vt100` with `scrollback_len = 0` for minimal RAM footprint and a single reader thread.
pub struct PtyEditor {
    pub req: ExternalEditRequest,
    pub editor_label: String,
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn Child + Send + Sync>,
    rx: Receiver<Vec<u8>>,
    parser: vt100::Parser,
    pub rows: u16,
    pub cols: u16,
    eof: bool,
}

impl PtyEditor {
    pub fn spawn(req: ExternalEditRequest, rows: u16, cols: u16) -> Result<Self, String> {
        let rows = rows.max(4);
        let cols = cols.max(12);

        let editor_raw = std::env::var("EDITOR")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "vim".to_owned());
        let mut parts = editor_raw.split_whitespace();
        let bin = parts.next().ok_or_else(|| "EDITOR is empty".to_owned())?;
        let extra_args: Vec<&str> = parts.collect();

        let base_name = Path::new(bin)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(bin);
        let supports_plus_line = matches!(base_name, "vim" | "nvim" | "vi" | "view" | "nano");

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to open PTY: {e}"))?;

        let mut cmd = CommandBuilder::new(bin);
        for arg in extra_args {
            cmd.arg(arg);
        }
        if supports_plus_line && let Some(line) = req.line {
            cmd.arg(format!("+{line}"));
        }
        cmd.arg(&req.path);
        cmd.env("TERM", "xterm-256color");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Failed to launch editor '{bin}': {e}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Failed to clone PTY reader: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("Failed to take PTY writer: {e}"))?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Ok(Self {
            req,
            editor_label: base_name.to_owned(),
            master: pair.master,
            writer: Arc::new(Mutex::new(writer)),
            child,
            rx,
            parser: vt100::Parser::new(rows, cols, 0),
            rows,
            cols,
            eof: false,
        })
    }

    /// Drains any pending PTY output into the VT100 parser.
    /// Returns `(had_output, exited)`.
    pub fn poll(&mut self) -> (bool, bool) {
        let mut dirty = false;
        loop {
            match self.rx.try_recv() {
                Ok(bytes) => {
                    self.parser.process(&bytes);
                    dirty = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.eof = true;
                    break;
                }
            }
        }
        let exited = match self.child.try_wait() {
            Ok(Some(_)) => true,
            Ok(None) => self.eof,
            Err(_) => true,
        };
        (dirty, exited)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(4);
        let cols = cols.max(12);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.parser.set_size(rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn send_key(&self, key: KeyEvent) {
        let bytes = encode_key(key);
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(&bytes);
            let _ = w.flush();
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let border_style = if focused {
            Style::default().fg(Color::Magenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let block = Block::default()
            .title(format!(" {} [{}] ", self.req.rel_path, self.editor_label))
            .borders(Borders::ALL)
            .border_style(border_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if inner.width == 0 || inner.height == 0 {
            return;
        }
        self.resize(inner.height, inner.width);

        let screen = self.parser.screen();
        let buf = frame.buffer_mut();
        for r in 0..inner.height {
            for c in 0..inner.width {
                let dst = &mut buf[(inner.x + c, inner.y + r)];
                if let Some(cell) = screen.cell(r, c) {
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let sym = cell.contents();
                    if sym.is_empty() {
                        dst.set_symbol(" ");
                    } else {
                        dst.set_symbol(&sym);
                    }
                    let mut fg = map_vt_color(cell.fgcolor());
                    let mut bg = map_vt_color(cell.bgcolor());
                    if cell.inverse() {
                        std::mem::swap(&mut fg, &mut bg);
                    }
                    let mut style = Style::default().fg(fg).bg(bg);
                    if cell.bold() {
                        style = style.add_modifier(Modifier::BOLD);
                    }
                    if cell.italic() {
                        style = style.add_modifier(Modifier::ITALIC);
                    }
                    if cell.underline() {
                        style = style.add_modifier(Modifier::UNDERLINED);
                    }
                    dst.set_style(style);
                } else {
                    dst.set_symbol(" ");
                    dst.set_style(Style::default());
                }
            }
        }

        if focused && !screen.hide_cursor() {
            let (cr, cc) = screen.cursor_position();
            if cr < inner.height && cc < inner.width {
                frame.set_cursor_position((inner.x + cc, inner.y + cr));
            }
        }
    }
}

impl Drop for PtyEditor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn map_vt_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(idx) => Color::Indexed(idx),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn encode_key(key: KeyEvent) -> Vec<u8> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let mut out = Vec::new();
    if alt {
        out.push(0x1b);
    }
    match key.code {
        KeyCode::Char(c) if ctrl => {
            if c.is_ascii_alphabetic() {
                out.push((c.to_ascii_lowercase() as u8) - b'a' + 1);
            } else {
                match c {
                    ' ' | '@' => out.push(0),
                    '[' => out.push(27),
                    '\\' => out.push(28),
                    ']' => out.push(29),
                    '^' => out.push(30),
                    '_' => out.push(31),
                    _ => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    }
                }
            }
        }
        KeyCode::Char(c) => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Up => out.extend_from_slice(b"\x1b[A"),
        KeyCode::Down => out.extend_from_slice(b"\x1b[B"),
        KeyCode::Right => out.extend_from_slice(b"\x1b[C"),
        KeyCode::Left => out.extend_from_slice(b"\x1b[D"),
        KeyCode::Home => out.extend_from_slice(b"\x1b[H"),
        KeyCode::End => out.extend_from_slice(b"\x1b[F"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::F(n) => {
            let seq = match n {
                1 => b"\x1bOP".as_slice(),
                2 => b"\x1bOQ".as_slice(),
                3 => b"\x1bOR".as_slice(),
                4 => b"\x1bOS".as_slice(),
                5 => b"\x1b[15~".as_slice(),
                6 => b"\x1b[17~".as_slice(),
                7 => b"\x1b[18~".as_slice(),
                8 => b"\x1b[19~".as_slice(),
                9 => b"\x1b[20~".as_slice(),
                10 => b"\x1b[21~".as_slice(),
                11 => b"\x1b[23~".as_slice(),
                12 => b"\x1b[24~".as_slice(),
                _ => b"".as_slice(),
            };
            out.extend_from_slice(seq);
        }
        _ => {}
    }
    out
}
