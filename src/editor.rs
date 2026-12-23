use crate::domain::{NormalizedRect, Project, extract_underline_links};
use crate::error::DomainError;
use crate::pdf::PageBBoxes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEditor {
    pub original_slug: String,
    pub name: String,
    pub description: String,
    pub tags: String,
    pub active_field: usize,
    pub dirty: bool,
}

impl ProjectEditor {
    pub fn from_project(project: &Project) -> Self {
        Self {
            original_slug: project.slug.clone(),
            name: project.name.clone(),
            description: project.description.clone(),
            tags: project.tags.join(", "),
            active_field: 0,
            dirty: false,
        }
    }

    pub fn active_field_mut(&mut self) -> &mut String {
        match self.active_field {
            0 => &mut self.name,
            1 => &mut self.description,
            _ => &mut self.tags,
        }
    }

    pub fn next_field(&mut self) {
        self.active_field = (self.active_field + 1) % 3;
    }

    pub fn prev_field(&mut self) {
        self.active_field = (self.active_field + 2) % 3;
    }

    pub fn apply_to_project(&self, project: &mut Project) -> Result<(), DomainError> {
        project.rename(&self.name)?;
        project.description = self.description.trim().to_owned();
        project.tags = self
            .tags
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomEditor {
    pub project_slug: String,
    pub original_slug: String,
    pub title: String,
    pub chapters: Vec<String>,
    pub selected_chapter: usize,
    pub editing_title: bool,
    pub dirty: bool,
}

impl DomEditor {
    pub fn new(project_slug: String, slug: String, title: String, chapters: Vec<String>) -> Self {
        Self {
            project_slug,
            original_slug: slug,
            title,
            chapters,
            selected_chapter: 0,
            editing_title: true,
            dirty: false,
        }
    }

    pub fn move_chapter_down(&mut self) {
        if self.selected_chapter + 1 < self.chapters.len() {
            self.chapters
                .swap(self.selected_chapter, self.selected_chapter + 1);
            self.selected_chapter += 1;
            self.dirty = true;
        }
    }

    pub fn move_chapter_up(&mut self) {
        if self.selected_chapter > 0 && self.selected_chapter < self.chapters.len() {
            self.chapters
                .swap(self.selected_chapter, self.selected_chapter - 1);
            self.selected_chapter -= 1;
            self.dirty = true;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorVisualKind {
    Char,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorVisual {
    pub kind: EditorVisualKind,
    pub anchor_row: usize,
    pub anchor_col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterEditor {
    pub project_slug: String,
    pub dom_slug: String,
    pub rel_path: String,
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub insert_mode: bool,
    pub visual: Option<EditorVisual>,
    pub yank_register: Option<(EditorVisualKind, Vec<String>)>,
    pub yank_linewise: bool,
    pub dirty: bool,
    pub pending_g: bool,
    pub pending_d: bool,
    pub count_buffer: String,
    pub search_query: String,
    pub search_forward: bool,
    pub search_input: Option<(String, bool)>,
}

impl ChapterEditor {
    pub fn new(project_slug: String, dom_slug: String, rel_path: String, content: &str) -> Self {
        let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            project_slug,
            dom_slug,
            rel_path,
            lines,
            row: 0,
            col: 0,
            insert_mode: false,
            visual: None,
            yank_register: None,
            yank_linewise: false,
            dirty: false,
            pending_g: false,
            pending_d: false,
            count_buffer: String::new(),
            search_query: String::new(),
            search_forward: true,
            search_input: None,
        }
    }

    pub fn to_markdown(&self) -> String {
        let mut out = self.lines.join("\n");
        out.push('\n');
        out
    }

    pub fn current_line_len(&self) -> usize {
        self.lines
            .get(self.row)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    fn clamp_col(&mut self) {
        let len = self.current_line_len();
        if self.insert_mode {
            self.col = self.col.min(len);
        } else {
            self.col = self.col.min(len.saturating_sub(1));
        }
    }

    pub fn byte_index(line: &str, char_col: usize) -> usize {
        line.char_indices()
            .nth(char_col)
            .map(|(idx, _)| idx)
            .unwrap_or(line.len())
    }

    pub fn move_down(&mut self, count: usize) {
        self.row = self
            .row
            .saturating_add(count)
            .min(self.lines.len().saturating_sub(1));
        self.clamp_col();
    }

    pub fn move_up(&mut self, count: usize) {
        self.row = self.row.saturating_sub(count);
        self.clamp_col();
    }

    pub fn move_left(&mut self) {
        self.col = self.col.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.col = self.col.saturating_add(1);
        self.clamp_col();
    }

    pub fn move_line_start(&mut self) {
        self.col = 0;
    }

    pub fn move_line_end(&mut self) {
        self.col = self.current_line_len().saturating_sub(1);
    }

    fn char_class(ch: char) -> u8 {
        if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        }
    }

    /// Vim `w` motion: advances to the start of the next word across lines.
    pub fn move_word_forward(&mut self, count: usize) {
        for _ in 0..count {
            if self.lines.is_empty() {
                return;
            }
            let last_row = self.lines.len() - 1;
            let chars: Vec<char> = self.lines[self.row].chars().collect();
            if chars.is_empty() {
                if self.row < last_row {
                    self.row += 1;
                    self.col = 0;
                }
                continue;
            }

            let mut c = self.col.min(chars.len() - 1);
            let start_cls = Self::char_class(chars[c]);
            if start_cls != 0 {
                while c < chars.len() && Self::char_class(chars[c]) == start_cls {
                    c += 1;
                }
            }
            while c < chars.len() && Self::char_class(chars[c]) == 0 {
                c += 1;
            }

            if c < chars.len() {
                self.col = c;
            } else if self.row < last_row {
                self.row += 1;
                let next_chars: Vec<char> = self.lines[self.row].chars().collect();
                let mut nc = 0usize;
                while nc < next_chars.len() && Self::char_class(next_chars[nc]) == 0 {
                    nc += 1;
                }
                self.col = nc.min(next_chars.len().saturating_sub(1));
            } else {
                self.col = chars.len() - 1;
            }
        }
    }

    /// Vim `b` motion: moves back to the start of the previous word across lines.
    pub fn move_word_backward(&mut self, count: usize) {
        for _ in 0..count {
            if self.lines.is_empty() {
                return;
            }
            let mut r = self.row;
            let mut chars: Vec<char> = self.lines[r].chars().collect();
            let mut c = self.col.min(chars.len().saturating_sub(1));

            if c == 0 {
                if r == 0 {
                    self.row = 0;
                    self.col = 0;
                    return;
                }
                r -= 1;
                chars = self.lines[r].chars().collect();
                if chars.is_empty() {
                    self.row = r;
                    self.col = 0;
                    continue;
                }
                c = chars.len() - 1;
            } else {
                c -= 1;
            }

            // Skip whitespace backwards across line boundaries (stopping on empty lines).
            loop {
                if chars.is_empty() {
                    self.row = r;
                    self.col = 0;
                    break;
                }
                if Self::char_class(chars[c]) != 0 {
                    let target_cls = Self::char_class(chars[c]);
                    while c > 0 && Self::char_class(chars[c - 1]) == target_cls {
                        c -= 1;
                    }
                    self.row = r;
                    self.col = c;
                    break;
                }
                if c > 0 {
                    c -= 1;
                } else if r > 0 {
                    r -= 1;
                    chars = self.lines[r].chars().collect();
                    c = chars.len().saturating_sub(1);
                } else {
                    self.row = 0;
                    self.col = 0;
                    break;
                }
            }
        }
    }

    pub fn enter_visual(&mut self, kind: EditorVisualKind) {
        self.insert_mode = false;
        self.visual = Some(EditorVisual {
            kind,
            anchor_row: self.row,
            anchor_col: self.col,
        });
    }

    pub fn exit_visual(&mut self) {
        self.visual = None;
    }

    pub fn swap_visual_anchor(&mut self) {
        if let Some(vis) = self.visual.as_mut() {
            std::mem::swap(&mut self.row, &mut vis.anchor_row);
            std::mem::swap(&mut self.col, &mut vis.anchor_col);
        }
    }

    /// Returns `(start_col, end_col_excl)` highlighted on `row_idx` for active Visual selection.
    pub fn visual_span_for_row(&self, row_idx: usize) -> Option<(usize, usize)> {
        let vis = self.visual.as_ref()?;
        let line = self.lines.get(row_idx)?;
        let len = line.chars().count();
        let (sr, sc, er, ec) = if (vis.anchor_row, vis.anchor_col) <= (self.row, self.col) {
            (vis.anchor_row, vis.anchor_col, self.row, self.col)
        } else {
            (self.row, self.col, vis.anchor_row, vis.anchor_col)
        };
        match vis.kind {
            EditorVisualKind::Char => {
                if row_idx < sr || row_idx > er {
                    return None;
                }
                if len == 0 {
                    return Some((0, 0));
                }
                let start = if row_idx == sr { sc.min(len) } else { 0 };
                let end = if row_idx == er {
                    ec.saturating_add(1).min(len)
                } else {
                    len
                };
                Some((start, end.max(start)))
            }
            EditorVisualKind::Block => {
                let r_min = vis.anchor_row.min(self.row);
                let r_max = vis.anchor_row.max(self.row);
                if row_idx < r_min || row_idx > r_max {
                    return None;
                }
                let c_min = vis.anchor_col.min(self.col);
                let c_max = vis.anchor_col.max(self.col).saturating_add(1);
                Some((c_min.min(len), c_max.min(len)))
            }
        }
    }

    /// Yanks active Visual or Visual-Block selection into `yank_register` and exits Visual mode.
    pub fn yank_visual(&mut self) -> bool {
        let Some(vis) = self.visual.take() else {
            return false;
        };
        match vis.kind {
            EditorVisualKind::Char => {
                let ((sr, sc), (er, ec)) =
                    if (vis.anchor_row, vis.anchor_col) <= (self.row, self.col) {
                        ((vis.anchor_row, vis.anchor_col), (self.row, self.col))
                    } else {
                        ((self.row, self.col), (vis.anchor_row, vis.anchor_col))
                    };
                let mut chunks = Vec::new();
                for r in sr..=er {
                    let Some(line) = self.lines.get(r) else {
                        continue;
                    };
                    let len = line.chars().count();
                    let s = if r == sr { sc.min(len) } else { 0 };
                    let e = if r == er {
                        ec.saturating_add(1).min(len)
                    } else {
                        len
                    };
                    let sb = Self::byte_index(line, s);
                    let eb = Self::byte_index(line, e.max(s));
                    chunks.push(line[sb..eb].to_owned());
                }
                self.yank_register = Some((EditorVisualKind::Char, chunks));
                self.yank_linewise = false;
                self.row = sr;
                self.col = sc;
                self.clamp_col();
            }
            EditorVisualKind::Block => {
                let r_min = vis.anchor_row.min(self.row);
                let r_max = vis.anchor_row.max(self.row);
                let c_min = vis.anchor_col.min(self.col);
                let c_max = vis.anchor_col.max(self.col).saturating_add(1);
                let mut chunks = Vec::new();
                for r in r_min..=r_max {
                    let Some(line) = self.lines.get(r) else {
                        continue;
                    };
                    let len = line.chars().count();
                    let sb = Self::byte_index(line, c_min.min(len));
                    let eb = Self::byte_index(line, c_max.min(len));
                    chunks.push(line[sb..eb].to_owned());
                }
                self.yank_register = Some((EditorVisualKind::Block, chunks));
                self.yank_linewise = false;
                self.row = r_min;
                self.col = c_min;
                self.clamp_col();
            }
        }
        true
    }

    /// Deletes active Visual or Visual-Block selection, stores it in `yank_register`,
    /// marks the buffer dirty, and exits Visual mode.
    pub fn delete_visual(&mut self) -> bool {
        let Some(vis) = self.visual.take() else {
            return false;
        };
        match vis.kind {
            EditorVisualKind::Char => {
                let ((sr, sc), (er, ec)) =
                    if (vis.anchor_row, vis.anchor_col) <= (self.row, self.col) {
                        ((vis.anchor_row, vis.anchor_col), (self.row, self.col))
                    } else {
                        ((self.row, self.col), (vis.anchor_row, vis.anchor_col))
                    };
                let mut yanked = Vec::new();
                if sr == er {
                    let line = &mut self.lines[sr];
                    let len = line.chars().count();
                    let s = sc.min(len);
                    let e = ec.saturating_add(1).min(len);
                    let sb = Self::byte_index(line, s);
                    let eb = Self::byte_index(line, e.max(s));
                    yanked.push(line[sb..eb].to_owned());
                    line.replace_range(sb..eb, "");
                } else {
                    let first = &self.lines[sr];
                    let first_sb = Self::byte_index(first, sc.min(first.chars().count()));
                    let prefix = first[..first_sb].to_owned();
                    yanked.push(first[first_sb..].to_owned());

                    for r in (sr + 1)..er {
                        yanked.push(self.lines[r].clone());
                    }

                    let last = &self.lines[er];
                    let last_eb =
                        Self::byte_index(last, ec.saturating_add(1).min(last.chars().count()));
                    yanked.push(last[..last_eb].to_owned());
                    let suffix = last[last_eb..].to_owned();

                    self.lines[sr] = format!("{prefix}{suffix}");
                    self.lines.drain((sr + 1)..=er);
                }
                self.yank_register = Some((EditorVisualKind::Char, yanked));
                self.yank_linewise = false;
                self.row = sr.min(self.lines.len().saturating_sub(1));
                self.col = sc;
                self.clamp_col();
            }
            EditorVisualKind::Block => {
                let r_min = vis.anchor_row.min(self.row);
                let r_max = vis.anchor_row.max(self.row).min(self.lines.len().saturating_sub(1));
                let c_min = vis.anchor_col.min(self.col);
                let c_max = vis.anchor_col.max(self.col).saturating_add(1);
                let mut yanked = Vec::new();
                for r in r_min..=r_max {
                    let line = &mut self.lines[r];
                    let len = line.chars().count();
                    let sb = Self::byte_index(line, c_min.min(len));
                    let eb = Self::byte_index(line, c_max.min(len));
                    yanked.push(line[sb..eb].to_owned());
                    line.replace_range(sb..eb, "");
                }
                self.yank_register = Some((EditorVisualKind::Block, yanked));
                self.yank_linewise = false;
                self.row = r_min;
                self.col = c_min;
                self.clamp_col();
            }
        }
        self.dirty = true;
        true
    }

    /// Pastes `yank_register` after (or before if `before` is true) the cursor.
    pub fn paste_register(&mut self, before: bool) -> bool {
        let Some((kind, chunks)) = self.yank_register.clone() else {
            return false;
        };
        if chunks.is_empty() {
            return false;
        }
        if self.yank_linewise {
            let insert_at = if before {
                self.row
            } else {
                (self.row + 1).min(self.lines.len())
            };
            for (offset, line) in chunks.into_iter().enumerate() {
                self.lines.insert(insert_at + offset, line);
            }
            self.row = insert_at;
            self.col = 0;
            self.clamp_col();
            self.dirty = true;
            return true;
        }
        match kind {
            EditorVisualKind::Char => {
                let insert_col = if before {
                    self.col
                } else {
                    (self.col + 1).min(self.current_line_len())
                };
                if chunks.len() == 1 {
                    let line = &mut self.lines[self.row];
                    let idx = Self::byte_index(line, insert_col);
                    line.insert_str(idx, &chunks[0]);
                    self.col = insert_col + chunks[0].chars().count().saturating_sub(1);
                } else {
                    let line = &mut self.lines[self.row];
                    let idx = Self::byte_index(line, insert_col);
                    let tail = line.split_off(idx);
                    line.push_str(&chunks[0]);
                    let mut insert_at = self.row + 1;
                    for mid in &chunks[1..chunks.len() - 1] {
                        self.lines.insert(insert_at, mid.clone());
                        insert_at += 1;
                    }
                    let last = format!("{}{}", chunks[chunks.len() - 1], tail);
                    self.lines.insert(insert_at, last);
                    self.row = insert_at;
                    self.col = chunks[chunks.len() - 1].chars().count().saturating_sub(1);
                }
            }
            EditorVisualKind::Block => {
                let insert_col = if before {
                    self.col
                } else {
                    (self.col + 1).min(self.current_line_len())
                };
                for (offset, piece) in chunks.iter().enumerate() {
                    let r = self.row + offset;
                    if r >= self.lines.len() {
                        self.lines.push(String::new());
                    }
                    let line = &mut self.lines[r];
                    let cur_len = line.chars().count();
                    if cur_len < insert_col {
                        line.push_str(&" ".repeat(insert_col - cur_len));
                    }
                    let idx = Self::byte_index(line, insert_col);
                    line.insert_str(idx, piece);
                }
                self.col = insert_col;
            }
        }
        self.clamp_col();
        self.dirty = true;
        true
    }

    pub fn jump_top(&mut self) {
        self.row = 0;
        self.clamp_col();
    }

    pub fn jump_bottom(&mut self) {
        self.row = self.lines.len().saturating_sub(1);
        self.clamp_col();
    }

    pub fn jump_to_line(&mut self, one_based_line: usize) {
        let max_row = self.lines.len().saturating_sub(1);
        self.row = one_based_line.saturating_sub(1).min(max_row);
        self.clamp_col();
    }

    pub fn insert_char(&mut self, ch: char) {
        let line = &mut self.lines[self.row];
        let idx = Self::byte_index(line, self.col);
        line.insert(idx, ch);
        self.col += 1;
        self.dirty = true;
    }

    pub fn backspace(&mut self) {
        if self.col > 0 {
            let line = &mut self.lines[self.row];
            let end = Self::byte_index(line, self.col);
            let start = Self::byte_index(line, self.col - 1);
            line.replace_range(start..end, "");
            self.col -= 1;
            self.dirty = true;
        } else if self.row > 0 {
            let tail = self.lines.remove(self.row);
            self.row -= 1;
            let prev_len = self.lines[self.row].chars().count();
            self.lines[self.row].push_str(&tail);
            self.col = prev_len;
            self.dirty = true;
        }
    }

    pub fn delete_char(&mut self) {
        let line = &mut self.lines[self.row];
        let len = line.chars().count();
        if self.col < len {
            let start = Self::byte_index(line, self.col);
            let end = Self::byte_index(line, self.col + 1);
            line.replace_range(start..end, "");
            self.dirty = true;
            self.clamp_col();
        }
    }

    /// Vim `dd`: deletes `count` line(s) starting at `self.row`, yanking linewise.
    pub fn delete_lines(&mut self, count: usize) {
        if self.lines.is_empty() || count == 0 {
            return;
        }
        let end = self.row.saturating_add(count).min(self.lines.len());
        let removed: Vec<String> = self.lines.drain(self.row..end).collect();
        self.yank_register = Some((EditorVisualKind::Char, removed));
        self.yank_linewise = true;
        if self.lines.is_empty() {
            self.lines.push(String::new());
            self.row = 0;
        } else {
            self.row = self.row.min(self.lines.len() - 1);
        }
        self.col = 0;
        self.dirty = true;
    }

    /// Vim `dw`: deletes `count` word(s) forward from the cursor (yanks charwise).
    pub fn delete_word_forward(&mut self, count: usize) {
        let mut yanked = String::new();
        for _ in 0..count {
            if self.lines.is_empty() {
                break;
            }
            let line = &self.lines[self.row];
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                if self.row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.row + 1);
                    self.lines[self.row].push_str(&next);
                    yanked.push('\n');
                    self.dirty = true;
                }
                continue;
            }
            let start = self.col.min(chars.len() - 1);
            let mut end = start;
            let start_cls = Self::char_class(chars[end]);
            if start_cls != 0 {
                while end < chars.len() && Self::char_class(chars[end]) == start_cls {
                    end += 1;
                }
            }
            while end < chars.len() && Self::char_class(chars[end]) == 0 {
                end += 1;
            }
            let sb = Self::byte_index(&self.lines[self.row], start);
            let eb = Self::byte_index(&self.lines[self.row], end);
            yanked.push_str(&self.lines[self.row][sb..eb]);
            self.lines[self.row].replace_range(sb..eb, "");
            self.col = start;
            self.clamp_col();
            self.dirty = true;
        }
        if !yanked.is_empty() {
            self.yank_register = Some((EditorVisualKind::Char, vec![yanked]));
            self.yank_linewise = false;
        }
    }

    /// Vim `D`: deletes from the cursor to the end of the current line.
    pub fn delete_to_line_end(&mut self) {
        let line = &mut self.lines[self.row];
        let len = line.chars().count();
        if self.col < len {
            let start = Self::byte_index(line, self.col);
            let removed = line.split_off(start);
            self.yank_register = Some((EditorVisualKind::Char, vec![removed]));
            self.yank_linewise = false;
            self.dirty = true;
            self.clamp_col();
        }
    }

    pub fn insert_newline(&mut self) {
        let line = &mut self.lines[self.row];
        let idx = Self::byte_index(line, self.col);
        let rest = line.split_off(idx);
        self.row += 1;
        self.lines.insert(self.row, rest);
        self.col = 0;
        self.dirty = true;
    }

    pub fn open_line_below(&mut self) {
        self.row += 1;
        self.lines.insert(self.row, String::new());
        self.col = 0;
        self.insert_mode = true;
        self.dirty = true;
    }

    pub fn open_line_above(&mut self) {
        self.lines.insert(self.row, String::new());
        self.col = 0;
        self.insert_mode = true;
        self.dirty = true;
    }

    pub fn append_text(&mut self, snippet: &str) {
        if !self.lines.last().is_some_and(String::is_empty) {
            self.lines.push(String::new());
        }
        for line in snippet.lines() {
            self.lines.push(line.to_owned());
        }
        self.dirty = true;
    }

    /// Returns the first `copinote://ul/<id>` underline ID on the current cursor line, if any.
    pub fn underline_id_at_cursor(&self) -> Option<String> {
        let line = self.lines.get(self.row)?;
        extract_underline_links(line)
            .into_iter()
            .next()
            .map(|l| l.underline_id)
    }

    /// Starts an inline forward (`f`) or backward (`F`) search prompt inside the editor.
    pub fn start_search(&mut self, forward: bool) {
        self.pending_g = false;
        self.pending_d = false;
        self.count_buffer.clear();
        self.search_input = Some((String::new(), forward));
    }

    pub fn clear_search(&mut self) {
        self.search_input = None;
        self.search_query.clear();
    }

    /// Returns all case-insensitive `(start_char, end_char_excl)` matches of `query` in `line`.
    pub fn search_matches_in_line(line: &str, query: &str) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let hay: Vec<char> = line.chars().flat_map(char::to_lowercase).collect();
        let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        if needle.is_empty() || needle.len() > hay.len() {
            return Vec::new();
        }
        // Map lowercase char positions back to original char indices (handles 1:1 ASCII/Unicode safely).
        let mut orig_map = Vec::with_capacity(hay.len());
        for (orig_idx, ch) in line.chars().enumerate() {
            for _ in ch.to_lowercase() {
                orig_map.push(orig_idx);
            }
        }
        let mut matches = Vec::new();
        let mut i = 0usize;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()] == needle[..] {
                let start = orig_map[i];
                let end = orig_map[i + needle.len() - 1] + 1;
                matches.push((start, end));
                i += needle.len();
            } else {
                i += 1;
            }
        }
        matches
    }

    /// Jumps to the next (or previous when `!forward`) match of `self.search_query`, wrapping around.
    pub fn find_next_match(&mut self, forward: bool) -> bool {
        if self.search_query.is_empty() || self.lines.is_empty() {
            return false;
        }
        let mut all_matches: Vec<(usize, usize)> = Vec::new();
        for (r, line) in self.lines.iter().enumerate() {
            for (sc, _) in Self::search_matches_in_line(line, &self.search_query) {
                all_matches.push((r, sc));
            }
        }
        if all_matches.is_empty() {
            return false;
        }
        let cur = (self.row, self.col);
        let target = if forward {
            all_matches
                .iter()
                .copied()
                .find(|&pos| pos > cur)
                .unwrap_or(all_matches[0])
        } else {
            all_matches
                .iter()
                .rev()
                .copied()
                .find(|&pos| pos < cur)
                .unwrap_or(*all_matches.last().unwrap())
        };
        self.row = target.0;
        self.col = target.1;
        self.clamp_col();
        true
    }

    pub fn take_count(&mut self) -> usize {
        if self.count_buffer.is_empty() {
            return 1;
        }
        let n = self.count_buffer.parse::<usize>().unwrap_or(1).max(1);
        self.count_buffer.clear();
        n
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RightEditor {
    Project(ProjectEditor),
    Dom(DomEditor),
    Chapter(ChapterEditor),
    Note(ChapterEditor),
}

impl RightEditor {
    pub fn is_dirty(&self) -> bool {
        match self {
            Self::Project(e) => e.dirty,
            Self::Dom(e) => e.dirty,
            Self::Chapter(e) | Self::Note(e) => e.dirty,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfAnnotateState {
    pub active: bool,
    pub line_idx: usize,
    pub word_idx: usize,
    pub visual_anchor: Option<(usize, usize)>,
    pub active_underline_id: Option<String>,
}

impl PdfAnnotateState {
    pub fn reset_cursor(&mut self) {
        self.line_idx = 0;
        self.word_idx = 0;
        self.visual_anchor = None;
    }

    /// Moves cursor into `[vp_y0, vp_y1]` (normalized `[0.0, 1.0]`) ONLY if the current
    /// line is outside the visible viewport, keeping the exact last position otherwise.
    pub fn ensure_cursor_in_viewport(&mut self, page: &PageBBoxes, vp_y0: f64, vp_y1: f64) {
        if page.lines.is_empty() {
            return;
        }
        self.clamp(page);
        let cur = page.lines[self.line_idx].rect;
        if cur.y1 >= vp_y0 && cur.y0 <= vp_y1 {
            return;
        }
        if let Some((idx, _)) = page
            .lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.rect.y1 >= vp_y0 && l.rect.y0 <= vp_y1)
        {
            self.line_idx = idx;
            self.word_idx = 0;
            self.visual_anchor = None;
        } else if let Some((idx, _)) = page.lines.iter().enumerate().min_by(|(_, a), (_, b)| {
            let da = (a.rect.y0 - vp_y0).abs();
            let db = (b.rect.y0 - vp_y0).abs();
            da.total_cmp(&db)
        }) {
            self.line_idx = idx;
            self.word_idx = 0;
            self.visual_anchor = None;
        }
    }

    pub fn clamp(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            self.line_idx = 0;
            self.word_idx = 0;
            self.visual_anchor = None;
            return;
        }
        self.line_idx = self.line_idx.min(page.lines.len() - 1);
        let word_count = page.lines[self.line_idx].words.len();
        self.word_idx = if word_count == 0 {
            0
        } else {
            self.word_idx.min(word_count - 1)
        };
    }

    pub fn move_word_right(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            return;
        }
        self.clamp(page);
        let words_len = page.lines[self.line_idx].words.len();
        if self.word_idx + 1 < words_len {
            self.word_idx += 1;
        } else if self.line_idx + 1 < page.lines.len() {
            self.line_idx += 1;
            self.word_idx = 0;
        }
    }

    pub fn move_word_left(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            return;
        }
        self.clamp(page);
        if self.word_idx > 0 {
            self.word_idx -= 1;
        } else if self.line_idx > 0 {
            self.line_idx -= 1;
            self.word_idx = page.lines[self.line_idx].words.len().saturating_sub(1);
        }
    }

    pub fn move_line_down(&mut self, page: &PageBBoxes, count: usize) {
        if page.lines.is_empty() {
            return;
        }
        self.line_idx = self
            .line_idx
            .saturating_add(count)
            .min(page.lines.len() - 1);
        self.clamp(page);
    }

    pub fn move_line_up(&mut self, page: &PageBBoxes, count: usize) {
        if page.lines.is_empty() {
            return;
        }
        self.line_idx = self.line_idx.saturating_sub(count);
        self.clamp(page);
    }

    pub fn move_line_end(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            return;
        }
        self.clamp(page);
        self.word_idx = page.lines[self.line_idx].words.len().saturating_sub(1);
    }

    pub fn jump_top(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            return;
        }
        self.line_idx = 0;
        self.word_idx = 0;
        self.clamp(page);
    }

    pub fn jump_bottom(&mut self, page: &PageBBoxes) {
        if page.lines.is_empty() {
            return;
        }
        self.line_idx = page.lines.len() - 1;
        self.word_idx = 0;
        self.clamp(page);
    }

    pub fn jump_to_line(&mut self, page: &PageBBoxes, one_based_line: usize) {
        if page.lines.is_empty() {
            return;
        }
        self.line_idx = one_based_line
            .saturating_sub(1)
            .min(page.lines.len() - 1);
        self.word_idx = 0;
        self.clamp(page);
    }

    pub fn toggle_visual(&mut self) {
        if self.visual_anchor.is_some() {
            self.visual_anchor = None;
        } else {
            self.visual_anchor = Some((self.line_idx, self.word_idx));
        }
    }

    /// Computes normalized per-line rectangles and the extracted quote text for the current
    /// word cursor (or visual range). Multi-line selections emit one `NormalizedRect` per line.
    pub fn selection_rects_and_quote(&self, page: &PageBBoxes) -> (Vec<NormalizedRect>, String) {
        if page.lines.is_empty() {
            return (Vec::new(), String::new());
        }

        let current = (self.line_idx, self.word_idx);
        let anchor = self.visual_anchor.unwrap_or(current);
        let (start, end) = if anchor <= current {
            (anchor, current)
        } else {
            (current, anchor)
        };

        let mut rects = Vec::new();
        let mut quote_parts = Vec::new();

        for l in start.0..=end.0.min(page.lines.len() - 1) {
            let line = &page.lines[l];
            if line.words.is_empty() {
                continue;
            }
            let w_start = if l == start.0 {
                start.1.min(line.words.len() - 1)
            } else {
                0
            };
            let w_end = if l == end.0 {
                end.1.min(line.words.len() - 1)
            } else {
                line.words.len() - 1
            };
            if w_start > w_end {
                continue;
            }

            let slice = &line.words[w_start..=w_end];
            let x0 = slice.iter().map(|w| w.rect.x0).fold(f64::INFINITY, f64::min);
            let y0 = slice.iter().map(|w| w.rect.y0).fold(f64::INFINITY, f64::min);
            let x1 = slice
                .iter()
                .map(|w| w.rect.x1)
                .fold(f64::NEG_INFINITY, f64::max);
            let y1 = slice
                .iter()
                .map(|w| w.rect.y1)
                .fold(f64::NEG_INFINITY, f64::max);

            if let Ok(rect) = NormalizedRect::new(x0, y0, x1, y1) {
                rects.push(rect);
                quote_parts.push(
                    slice
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }

        (rects, quote_parts.join(" "))
    }
}
