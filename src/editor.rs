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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterEditor {
    pub project_slug: String,
    pub dom_slug: String,
    pub rel_path: String,
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub insert_mode: bool,
    pub dirty: bool,
    pub pending_g: bool,
    pub count_buffer: String,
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
            dirty: false,
            pending_g: false,
            count_buffer: String::new(),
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

    pub fn jump_top(&mut self) {
        self.row = 0;
        self.clamp_col();
    }

    pub fn jump_bottom(&mut self) {
        self.row = self.lines.len().saturating_sub(1);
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
}

impl RightEditor {
    pub fn is_dirty(&self) -> bool {
        match self {
            Self::Project(e) => e.dirty,
            Self::Dom(e) => e.dirty,
            Self::Chapter(e) => e.dirty,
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
