use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, mpsc};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::DynamicImage;
use ratatui::layout::Rect;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::{FilterType, Resize};

use crate::command::{autocomplete_candidate, command_takes_args, handlers, suggest_commands};
use crate::domain::chapter::{remove_underline_quote, remove_underline_references};
use crate::domain::{
    ChapterSavePoint, ChapterSection, NormalizedRect, Underline, contains_underline_quote,
    format_underline_quote, normalize_blockquote_text, resolve_chapter_page, slugify,
    strip_legacy_underline_link_lines,
};
use crate::editor::{
    ChapterEditor, DomEditor, EditorVisualKind, PdfAnnotateState, ProjectEditor, RightEditor,
};
use crate::error::Result;
use crate::pdf::cache::{
    DEFAULT_RENDER_DPI, clear_rendered_page_pngs, get_or_extract_all_page_bboxes,
    get_or_extract_outline, get_or_extract_page_bboxes, get_or_render_page,
};
use crate::pdf::overlay::{apply_underlines_into, draw_highlight_rect};
use crate::pdf::poppler::PopplerBackend;
use crate::pdf::sixel::{FastSixel, should_use_tmux_passthrough};
use crate::pdf::{OutlineEntry, PageBBoxes, PdfBackend};
use crate::picker::{FilePicker, PickOutcome, SystemFilePicker};
use crate::remote::sync::AutoSyncWorker;
use crate::remote::{RemoteStorage, SyncStatus};
use crate::storage::{Repository, fs as storage_fs};
use image::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
    FuzzySearch,
    Visual,
    VisualBlock,
    ConfirmDelete,
    ConfirmPaste,
    ConfirmQuit,
    Help,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Command => "COMMAND",
            Self::FuzzySearch => "FUZZY",
            Self::Visual => "VIM VISUAL",
            Self::VisualBlock => "VIM V-BLOCK",
            Self::ConfirmDelete => "DELETE",
            Self::ConfirmPaste => "PASTE",
            Self::ConfirmQuit => "CONFIRM",
            Self::Help => "HELP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Browser,
    LiveNote,
    RightPanel,
}

impl Focus {
    pub fn next(self) -> Self {
        match self {
            Self::Browser => Self::LiveNote,
            Self::LiveNote => Self::RightPanel,
            Self::RightPanel => Self::Browser,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::LiveNote => "Live Note",
            Self::RightPanel => "Panel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusLevel {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub level: StatusLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityRef {
    Project {
        slug: String,
        name: String,
    },
    Note {
        project_slug: String,
        rel_path: String,
        display_name: String,
    },
    Dom {
        project_slug: String,
        slug: String,
        title: String,
    },
    Pdf {
        project_slug: String,
        dom_slug: String,
        filename: String,
    },
    Chapter {
        project_slug: String,
        dom_slug: String,
        rel_path: String,
        display_name: String,
    },
}

fn outline_to_section(entry: &OutlineEntry) -> ChapterSection {
    ChapterSection {
        title: entry.title.clone(),
        page: entry.page.max(1),
        children: entry.children.iter().map(outline_to_section).collect(),
    }
}

fn is_part_container(entry: &OutlineEntry) -> bool {
    if entry.children.is_empty() {
        return false;
    }
    let lower = entry.title.trim().to_ascii_lowercase();
    for prefix in ["part", "volume", "unit", "book", "module"] {
        if lower == prefix {
            return true;
        }
        if let Some(rest) = lower.strip_prefix(prefix)
            && matches!(rest.as_bytes().first(), Some(b' ' | b'\t' | b':'))
        {
            return true;
        }
    }
    false
}

fn is_non_chapter_front_or_back_matter(title: &str) -> bool {
    let norm: String = title
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "table of contents"
            | "contents"
            | "about this edition"
            | "about the author"
            | "about the authors"
            | "preface"
            | "foreword"
            | "copyright"
            | "acknowledgments"
            | "acknowledgements"
            | "dedication"
            | "index"
            | "cover"
            | "title page"
            | "half title"
            | "colophon"
            | "errata"
            | "list of figures"
            | "list of tables"
    )
}

/// Flattens `Part ...` container nodes into their child chapters and skips common
/// front/back-matter entries. Falls back to the raw outline if filtering would drop everything.
pub fn extract_chapter_entries(outline: &[OutlineEntry]) -> Vec<ChapterSection> {
    fn collect<'a>(entries: &'a [OutlineEntry], out: &mut Vec<&'a OutlineEntry>) {
        for entry in entries {
            if is_part_container(entry) {
                collect(&entry.children, out);
            } else if !is_non_chapter_front_or_back_matter(&entry.title) {
                out.push(entry);
            }
        }
    }

    let mut filtered = Vec::new();
    collect(outline, &mut filtered);
    if filtered.is_empty() {
        outline.iter().map(outline_to_section).collect()
    } else {
        filtered.into_iter().map(outline_to_section).collect()
    }
}

fn normalize_quote(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn rects_nearly_equal(
    a: &[crate::domain::NormalizedRect],
    b: &[crate::domain::NormalizedRect],
) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    const EPS: f64 = 0.008;
    a.iter().zip(b.iter()).all(|(ra, rb)| {
        (ra.x0 - rb.x0).abs() <= EPS
            && (ra.y0 - rb.y0).abs() <= EPS
            && (ra.x1 - rb.x1).abs() <= EPS
            && (ra.y1 - rb.y1).abs() <= EPS
    })
}

/// Extracts words from `page` overlapping `rects`. For thin underline strokes (`height < 0.014`
/// or subtypes `"Underline" | "Squiggly" | "Line" | "Ink"`), extends the vertical match window
/// upward so words sitting right *above* the baseline stroke are captured cleanly.
pub fn extract_text_for_rects(
    page: &PageBBoxes,
    rects: &[crate::domain::NormalizedRect],
    subtype: &str,
) -> String {
    const X_PAD: f64 = 0.004;
    const Y_BOT_PAD: f64 = 0.005;
    const Y_TOP_PAD_THIN: f64 = 0.028;
    const Y_TOP_PAD_NORM: f64 = 0.004;

    let is_stroke_subtype = matches!(subtype, "Underline" | "Squiggly" | "Line" | "Ink");
    let mut words = Vec::new();
    for rect in rects {
        let thin = is_stroke_subtype || (rect.y1 - rect.y0) < 0.014;
        let top_pad = if thin { Y_TOP_PAD_THIN } else { Y_TOP_PAD_NORM };
        let y_lo = rect.y0 - top_pad;
        let y_hi = rect.y1 + Y_BOT_PAD;

        let mut matching_lines: Vec<(f64, Vec<&str>)> = Vec::new();
        for line in &page.lines {
            let line_words: Vec<&str> = line
                .words
                .iter()
                .filter(|word| {
                    let cx = (word.rect.x0 + word.rect.x1) * 0.5;
                    let cy = (word.rect.y0 + word.rect.y1) * 0.5;
                    cx >= rect.x0 - X_PAD && cx <= rect.x1 + X_PAD && cy >= y_lo && cy <= y_hi
                })
                .map(|w| w.text.as_str())
                .collect();
            if !line_words.is_empty() {
                let line_mid_y = (line.rect.y0 + line.rect.y1) * 0.5;
                matching_lines.push((line_mid_y, line_words));
            }
        }

        if thin && matching_lines.len() > 1 {
            // For a thin underline stroke, keep only the closest line sitting above/at the stroke.
            let target_y = rect.y0;
            if let Some((_, best)) = matching_lines
                .into_iter()
                .min_by(|(ay, _), (by, _)| (target_y - ay).abs().total_cmp(&(target_y - by).abs()))
            {
                words.extend(best);
            }
        } else {
            for (_, lw) in matching_lines {
                words.extend(lw);
            }
        }
    }
    words.join(" ")
}

/// Orders chapter relative paths in recursive parent->child pre-order, returning
/// `(rel_path, depth, has_children)`. Preserves sibling order from `chapters`.
fn order_chapters_preorder(chapters: &[String]) -> Vec<(String, usize, bool)> {
    let all_set: HashSet<&str> = chapters.iter().map(String::as_str).collect();
    let mut children_map: std::collections::HashMap<Option<&str>, Vec<&str>> =
        std::collections::HashMap::new();
    for rel in chapters {
        let parent = crate::domain::chapter::parent_chapter_rel(rel)
            .filter(|p| all_set.contains(p.as_str()));
        let key = parent.and_then(|p| all_set.get(p.as_str()).copied());
        children_map.entry(key).or_default().push(rel.as_str());
    }

    fn walk<'a>(
        children_map: &std::collections::HashMap<Option<&'a str>, Vec<&'a str>>,
        parent: Option<&'a str>,
        depth: usize,
        out: &mut Vec<(String, usize, bool)>,
    ) {
        let Some(list) = children_map.get(&parent) else {
            return;
        };
        for &rel in list {
            let has_children = children_map.get(&Some(rel)).is_some_and(|c| !c.is_empty());
            out.push((rel.to_owned(), depth, has_children));
            if has_children {
                walk(children_map, Some(rel), depth + 1, out);
            }
        }
    }

    let mut out = Vec::with_capacity(chapters.len());
    walk(&children_map, None, 0, &mut out);
    out
}

fn chapter_rel_slug(rel_path: &str) -> Option<String> {
    let trimmed = rel_path.strip_prefix("chapters/").unwrap_or(rel_path);
    let no_ext = trimmed.strip_suffix(".md")?;
    let mut parts: Vec<&str> = no_ext.split('/').collect();
    if let Some(last) = parts.last_mut() {
        let normalized = if let Some(rest) = last.strip_prefix('c')
            && let Some((prefix, slug)) = rest.split_once('.')
            && !prefix.is_empty()
            && prefix.chars().all(|c| c.is_ascii_digit())
            && !slug.is_empty()
        {
            slug
        } else {
            match last.split_once('-') {
                Some((prefix, rest))
                    if prefix.len() >= 2
                        && prefix.chars().all(|c| c.is_ascii_digit())
                        && !rest.is_empty() =>
                {
                    rest
                }
                _ => *last,
            }
        };
        *last = normalized;
    }
    Some(parts.join("/"))
}

impl EntityRef {
    pub fn display_kind(&self) -> &'static str {
        match self {
            Self::Project { .. } => "Project",
            Self::Note { .. } => "Note",
            Self::Dom { .. } => "DOM",
            Self::Pdf { .. } => "PDF",
            Self::Chapter { .. } => "Chapter",
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::Project { name, .. } => name,
            Self::Note { display_name, .. } => display_name,
            Self::Dom { title, .. } => title,
            Self::Pdf { filename, .. } => filename,
            Self::Chapter { display_name, .. } => display_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserNode {
    pub depth: usize,
    pub expandable: bool,
    pub expanded: bool,
    pub entity: EntityRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftPanelView {
    Browser,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RightPanelView {
    Hidden,
    OpenDom {
        project_slug: String,
        dom_slug: String,
    },
    Edit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub name: String,
    pub breadcrumb: String,
    pub entity: EntityRef,
    pub score: usize,
    pub matched_line: Option<usize>,
    pub matched_page: Option<usize>,
    pub snippet: Option<String>,
}

fn byte_index_at_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

fn fuzzy_score(query: &str, name: &str, breadcrumb: &str) -> Option<usize> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    if let Some(s) = subseq_score(&q, name) {
        return Some(1000 + s);
    }
    let full = format!("{breadcrumb} > {name}");
    subseq_score(&q, &full)
}

fn subseq_score(query: &[char], target: &str) -> Option<usize> {
    let t: Vec<char> = target.to_lowercase().chars().collect();
    let mut qi = 0usize;
    let mut score = 0usize;
    let mut prev_match: Option<usize> = None;
    for (ti, &ch) in t.iter().enumerate() {
        if ch == query[qi] {
            score += 1;
            if prev_match == Some(ti.wrapping_sub(1)) {
                score += 5;
            }
            if ti == 0 || matches!(t[ti - 1], ' ' | '-' | '_' | '>' | '/') {
                score += 4;
            }
            prev_match = Some(ti);
            qi += 1;
            if qi == query.len() {
                if t == query {
                    score += 50;
                } else if t.starts_with(query) {
                    score += 20;
                }
                return Some(score);
            }
        }
    }
    None
}

pub const PDF_SCROLL_STEP_PX: u32 = 160;
pub const PDF_ZOOM_MIN_PCT: u16 = 50;
pub const PDF_ZOOM_MAX_PCT: u16 = 250;
pub const PDF_ZOOM_STEP_PCT: u16 = 25;
pub const PDF_PROTOCOL_CACHE_CAP: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PdfCacheKey {
    pub project_slug: String,
    pub dom_slug: String,
    pub page: usize,
    pub dpi: u16,
    pub area_w: u16,
    pub area_h: u16,
    pub annotations_rev: u64,
}

/// Encoded page image: uses our fast zero-dep RLE Sixel encoder for `Sixel`
/// (avoiding `ratatui-image`'s slow Stucki dithering) and `Protocol` otherwise.
pub enum RenderedPageImage {
    FastSixel(FastSixel),
    Protocol(Protocol),
}

fn encode_page_image(
    picker: &Picker,
    image: DynamicImage,
    area: Rect,
    is_tmux: bool,
) -> Option<RenderedPageImage> {
    if picker.protocol_type() == ProtocolType::Sixel {
        Some(RenderedPageImage::FastSixel(FastSixel::from_image(
            &image,
            area,
            picker.font_size(),
            is_tmux,
        )))
    } else {
        picker
            .new_protocol(image, area, Resize::Fit(Some(FilterType::CatmullRom)))
            .ok()
            .map(RenderedPageImage::Protocol)
    }
}

struct PrefetchJob {
    key: PdfCacheKey,
    pdf_path: PathBuf,
    cache_dir: PathBuf,
    underlines: Vec<Underline>,
    picker: Picker,
    area: Rect,
    is_tmux: bool,
    backend: Arc<dyn PdfBackend>,
}

struct PrefetchResult {
    key: PdfCacheKey,
    image: RenderedPageImage,
    underline_count: usize,
}

struct WorkerQueue {
    jobs: VecDeque<PrefetchJob>,
    in_flight: HashSet<PdfCacheKey>,
    shutdown: bool,
}

struct PdfPrefetchWorker {
    queue: Arc<(Mutex<WorkerQueue>, Condvar)>,
    rx: mpsc::Receiver<PrefetchResult>,
}

impl Drop for PdfPrefetchWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.shutdown = true;
            cvar.notify_all();
        }
    }
}

impl PdfPrefetchWorker {
    fn spawn() -> Self {
        let queue = Arc::new((
            Mutex::new(WorkerQueue {
                jobs: VecDeque::new(),
                in_flight: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (res_tx, res_rx) = mpsc::channel::<PrefetchResult>();
        let q_bg = Arc::clone(&queue);

        std::thread::spawn(move || loop {
            let job = {
                let (lock, cvar) = &*q_bg;
                let mut q = match lock.lock() {
                    Ok(guard) => guard,
                    Err(_) => break,
                };
                while q.jobs.is_empty() && !q.shutdown {
                    q = match cvar.wait(q) {
                        Ok(guard) => guard,
                        Err(_) => return,
                    };
                }
                if q.shutdown {
                    break;
                }
                q.jobs.pop_front()
            };
            let Some(job) = job else {
                continue;
            };

            let outcome = (|| -> Option<RenderedPageImage> {
                let png_path = get_or_render_page(
                    job.backend.as_ref(),
                    &job.pdf_path,
                    &job.cache_dir,
                    job.key.page,
                    job.key.dpi,
                )
                .ok()?;
                let base = image::open(&png_path).ok()?;
                let ul_refs: Vec<&Underline> = job.underlines.iter().collect();
                let composited = apply_underlines_into(base, &ul_refs, None);
                encode_page_image(&job.picker, composited, job.area, job.is_tmux)
            })();

            if let Ok(mut q) = q_bg.0.lock() {
                q.in_flight.remove(&job.key);
            }
            if let Some(image) = outcome {
                let _ = res_tx.send(PrefetchResult {
                    key: job.key,
                    image,
                    underline_count: job.underlines.len(),
                });
            }
        });

        Self {
            queue,
            rx: res_rx,
        }
    }

    fn enqueue_prefetch(&self, job: PrefetchJob) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut q) = lock.lock()
            && q.in_flight.insert(job.key.clone())
        {
            q.jobs.push_back(job);
            cvar.notify_one();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfDisplayMode {
    Image,
    Text,
}

/// Parses `COPINOTE_IMAGE_PROTOCOL` (`kitty`, `sixel`, `iterm2`, `halfblocks`).
pub fn parse_image_protocol(raw: &str) -> Option<ProtocolType> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "kitty" => Some(ProtocolType::Kitty),
        "sixel" => Some(ProtocolType::Sixel),
        "iterm2" | "iterm" => Some(ProtocolType::Iterm2),
        "halfblocks" | "halfblock" => Some(ProtocolType::Halfblocks),
        _ => None,
    }
}

/// Parses `COPINOTE_FONT_SIZE` formatted as `WxH` (e.g. `10x20`).
pub fn parse_font_size(raw: &str) -> Option<(u16, u16)> {
    let (w, h) = raw.trim().split_once(['x', 'X', ','])?;
    let width = w.trim().parse::<u16>().ok().filter(|&v| v > 0)?;
    let height = h.trim().parse::<u16>().ok().filter(|&v| v > 0)?;
    Some((width, height))
}

/// Computes `(crop_x, crop_y, crop_w, crop_h, max_scroll_px)` for Fit-Width PDF rendering.
pub fn crop_fit_width_slice(
    img_w: u32,
    img_h: u32,
    vp_w: u32,
    vp_h: u32,
    zoom_pct: u16,
    scroll_px: u32,
) -> (u32, u32, u32, u32, u32) {
    if img_w == 0 || img_h == 0 || vp_w == 0 || vp_h == 0 {
        return (0, 0, img_w, img_h, 0);
    }
    let scale = 100.0 / zoom_pct.clamp(PDF_ZOOM_MIN_PCT, PDF_ZOOM_MAX_PCT) as f64;
    let crop_w = ((img_w as f64) * scale).round().clamp(1.0, img_w as f64) as u32;
    let crop_x = img_w.saturating_sub(crop_w) / 2;
    let crop_h = ((crop_w as f64) * (vp_h as f64) / (vp_w as f64))
        .round()
        .clamp(1.0, img_h as f64) as u32;
    let max_scroll_px = img_h.saturating_sub(crop_h);
    let clamped_y = scroll_px.min(max_scroll_px);
    (crop_x, clamped_y, crop_w, crop_h, max_scroll_px)
}

pub struct PdfViewerState {
    pub project_slug: String,
    pub dom_slug: String,
    pub dom_title: String,
    pub pdf_path: PathBuf,
    pub cache_dir: PathBuf,
    pub page_count: usize,
    pub current_page: usize,
    pub dpi: u16,
    pub display_mode: PdfDisplayMode,
    pub zoom_pct: u16,
    pub scroll_px: u32,
    pub max_scroll_px: u32,
    pub text_scroll: usize,
    pub max_text_scroll: usize,
    pub current_bboxes: Option<PageBBoxes>,
    pub composited_image: Option<DynamicImage>,
    pub last_slice_key: Option<(u32, u32, u32, u32, u16, u16)>,
    pub last_viewport: Option<(u16, u16)>,
    pub annotations_rev: u64,
    pub protocol: Option<RenderedPageImage>,
    pub protocol_key: Option<PdfCacheKey>,
    pub protocol_cache: VecDeque<(PdfCacheKey, usize, RenderedPageImage)>,
    pub loading_page: bool,
    pub page_underline_count: usize,
    pub annotate: PdfAnnotateState,
    pub pending_annotations: Option<crate::domain::AnnotationsFile>,
    pub dirty: bool,
    pub last_error: Option<String>,
    /// Lazy in-memory text index `(page_num, lines)` for Focus Mode `Ctrl-F` fuzzy search.
    pub search_index: Option<Vec<(usize, Vec<String>)>>,
}

impl PdfViewerState {
    pub fn current_cache_key(&self, area_w: u16, area_h: u16) -> PdfCacheKey {
        PdfCacheKey {
            project_slug: self.project_slug.clone(),
            dom_slug: self.dom_slug.clone(),
            page: self.current_page,
            dpi: self.dpi,
            area_w,
            area_h,
            annotations_rev: self.annotations_rev,
        }
    }

    pub fn cache_insert(
        &mut self,
        key: PdfCacheKey,
        underline_count: usize,
        image: RenderedPageImage,
    ) {
        self.protocol_cache.retain(|(k, _, _)| k != &key);
        self.protocol_cache.push_back((key, underline_count, image));
        while self.protocol_cache.len() > PDF_PROTOCOL_CACHE_CAP {
            self.protocol_cache.pop_front();
        }
    }

    pub fn cache_take(&mut self, key: &PdfCacheKey) -> Option<(usize, RenderedPageImage)> {
        let pos = self.protocol_cache.iter().position(|(k, _, _)| k == key)?;
        let (_, ul_count, image) = self.protocol_cache.remove(pos)?;
        Some((ul_count, image))
    }

    pub fn has_cached_protocol(&self, key: &PdfCacheKey) -> bool {
        self.protocol_key.as_ref() == Some(key)
            || self.protocol_cache.iter().any(|(k, _, _)| k == key)
    }

    pub fn invalidate_protocol_cache(&mut self) {
        self.annotations_rev = self.annotations_rev.wrapping_add(1);
        self.protocol_cache.clear();
        self.protocol_key = None;
        self.last_slice_key = None;
    }
    pub fn current_page_bboxes(&self) -> Option<&PageBBoxes> {
        self.current_bboxes
            .as_ref()
            .filter(|b| b.page == self.current_page)
    }

    pub fn current_page_is_scanned(&self) -> bool {
        self.current_page_bboxes()
            .is_some_and(PageBBoxes::is_scanned)
    }

    /// Returns crisp line-ordered text extracted from cached `bboxes` for the current page.
    pub fn page_text_lines(&self) -> Vec<String> {
        let Some(page) = self.current_page_bboxes() else {
            return Vec::new();
        };
        page.lines.iter().map(|line| line.joined_text()).collect()
    }

    pub fn selected_quote_preview(&self) -> String {
        let Some(page) = self.current_page_bboxes() else {
            return String::new();
        };
        let (_, quote) = self.annotate.selection_rects_and_quote(page);
        let mut chars = quote.chars();
        let snippet: String = chars.by_ref().take(48).collect();
        if chars.next().is_some() {
            format!("{snippet}...")
        } else {
            snippet
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    Entity(EntityRef),
    Batch(Vec<EntityRef>),
    Underline {
        project_slug: String,
        dom_slug: String,
        underline_id: String,
        ref_count: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PastePlacement {
    SameLevel,
    Nested,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPaste {
    pub items: Vec<EntityRef>,
    pub target: EntityRef,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDelete {
    pub target: DeleteTarget,
    pub prompt: String,
}

impl PendingDelete {
    pub fn from_entity(entity: EntityRef) -> Self {
        let prompt = match &entity {
            EntityRef::Project { name, slug } => {
                format!("Delete project '{name}' ({slug}), nested projects, and all DOMs? [y/N]")
            }
            EntityRef::Note { rel_path, .. } => {
                format!("Delete note '{rel_path}' and any nested child notes? [y/N]")
            }
            EntityRef::Dom { title, slug, .. } => {
                format!("Delete DOM '{title}' ({slug}), PDF, and all chapters? [y/N]")
            }
            EntityRef::Pdf { dom_slug, .. } => {
                format!("Delete DOM '{dom_slug}' (including its PDF and chapters)? [y/N]")
            }
            EntityRef::Chapter { rel_path, .. } => {
                format!("Delete chapter '{rel_path}'? [y/N]")
            }
        };
        Self {
            target: DeleteTarget::Entity(entity),
            prompt,
        }
    }

    pub fn for_underline(
        project_slug: String,
        dom_slug: String,
        underline_id: String,
        ref_count: usize,
    ) -> Self {
        let prompt = if ref_count > 0 {
            format!(
                "Delete underline '{underline_id}'? {ref_count} chapter link(s) will be removed. [y/N]"
            )
        } else {
            format!("Delete underline '{underline_id}'? [y/N]")
        };
        Self {
            target: DeleteTarget::Underline {
                project_slug,
                dom_slug,
                underline_id,
                ref_count,
            },
            prompt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterCell {
    pub text: String,
    pub is_current: bool,
}

/// Formats the relative line number gutter for a single row.
///
/// The current row displays its absolute 1-based line number **left-indented** at column 0,
/// while all other rows display their relative distance right-aligned in the inner column.
pub fn format_gutter_cell(row_idx: usize, cursor_idx: usize, total_rows: usize) -> GutterCell {
    let abs_digits = total_rows.max(1).to_string().len();
    let gutter_width = (abs_digits + 3).max(4);

    if row_idx == cursor_idx {
        let abs = row_idx + 1;
        GutterCell {
            text: format!("{abs:<gutter_width$}"),
            is_current: true,
        }
    } else {
        let rel = row_idx.abs_diff(cursor_idx);
        GutterCell {
            text: format!("{rel:>width$} ", width = gutter_width - 1),
            is_current: false,
        }
    }
}

/// Request to edit a note or chapter Markdown file in an external editor (`$EDITOR`, fallback `vim`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditRequest {
    pub path: PathBuf,
    pub project_slug: String,
    /// Empty string for standalone project notes.
    pub dom_slug: String,
    pub rel_path: String,
    /// Optional 1-indexed line number hint (e.g. from search results or Live Note cursor).
    pub line: Option<usize>,
}

pub struct App {
    repo: Repository,
    pdf_backend: Arc<dyn PdfBackend>,
    prefetch_worker: Option<PdfPrefetchWorker>,
    is_tmux: bool,
    file_picker: Arc<dyn FilePicker>,
    picker: Picker,
    pub pdf_viewer: Option<PdfViewerState>,
    pub active_editor: Option<RightEditor>,
    pub pty_editor: Option<crate::pty_editor::PtyEditor>,
    pub prev_right_panel: Option<RightPanelView>,
    pub live_note: Option<ChapterEditor>,
    pub left_panel: LeftPanelView,
    pub mode: Mode,
    pub focus: Focus,
    pub should_quit: bool,
    pub nodes: Vec<BrowserNode>,
    pub cursor: usize,
    pub count_buffer: String,
    pub pending_g: bool,
    pub pending_f: bool,
    pub pending_d: bool,
    pub pending_y: bool,
    pub visual_anchor: Option<usize>,
    pub browser_clipboard: Vec<EntityRef>,
    pub command_input: String,
    pub command_cursor: usize,
    pub command_hint_idx: Option<usize>,
    pub fuzzy_input: String,
    pub fuzzy_cursor: usize,
    pub fuzzy_selected: usize,
    pub global_search_only: bool,
    pub focus_content_search: bool,
    pub search_return_focus: Focus,
    pub last_focus_search_matches: Vec<FuzzyMatch>,
    pub last_focus_search_idx: usize,
    pub last_focus_search_query: String,
    pub pending_external_edit: Option<ExternalEditRequest>,
    pub command_history: Vec<String>,
    history_index: Option<usize>,
    pub status: Option<StatusMessage>,
    pub cached_breadcrumb: String,
    pub right_panel: RightPanelView,
    pub right_scroll: usize,
    pub last_opened_chapter: Option<(String, String, String)>,
    pub show_floating_browser: bool,
    pub floating_cursor: usize,
    pub floating_query: String,
    pub floating_target: Focus,
    pub pending_delete: Option<PendingDelete>,
    pub pending_paste: Option<PendingPaste>,
    pub expanded_projects: HashSet<String>,
    pub expanded_notes: HashSet<(String, String)>,
    pub expanded_doms: HashSet<(String, String)>,
    pub expanded_chapters: HashSet<(String, String, String)>,
    sync_worker: Option<AutoSyncWorker>,
    pub sync_status: SyncStatus,
    update_rx: Option<std::sync::mpsc::Receiver<crate::update::UpdateNotice>>,
    pub update_notice: Option<crate::update::UpdateNotice>,
    pub update_notice_dismissed: bool,
}

impl App {
    pub fn new(repo: Repository) -> Result<Self> {
        let mut app = Self::with_pdf_backend(repo, Arc::new(PopplerBackend::new()))?;
        let poppler_status = PopplerBackend::probe_tools();
        if !poppler_status.all_present() {
            let missing = poppler_status.missing().join(", ");
            app.set_status(
                StatusLevel::Error,
                format!("Poppler tools missing ({missing}): PDF viewing/underlining disabled"),
            );
        }
        Ok(app)
    }

    pub fn with_pdf_backend(repo: Repository, pdf_backend: Arc<dyn PdfBackend>) -> Result<Self> {
        let mut app = Self {
            repo,
            pdf_backend,
            prefetch_worker: None,
            is_tmux: should_use_tmux_passthrough(),
            file_picker: Arc::new(SystemFilePicker::new()),
            picker: Picker::from_fontsize((8, 16)),
            pdf_viewer: None,
            active_editor: None,
            pty_editor: None,
            prev_right_panel: None,
            live_note: None,
            left_panel: LeftPanelView::Browser,
            mode: Mode::Normal,
            focus: Focus::Browser,
            should_quit: false,
            nodes: Vec::new(),
            cursor: 0,
            count_buffer: String::new(),
            pending_g: false,
            pending_f: false,
            pending_d: false,
            pending_y: false,
            visual_anchor: None,
            browser_clipboard: Vec::new(),
            command_input: String::new(),
            command_cursor: 0,
            command_hint_idx: None,
            fuzzy_input: String::new(),
            fuzzy_cursor: 0,
            fuzzy_selected: 0,
            global_search_only: false,
            focus_content_search: false,
            search_return_focus: Focus::RightPanel,
            last_focus_search_matches: Vec::new(),
            last_focus_search_idx: 0,
            last_focus_search_query: String::new(),
            pending_external_edit: None,
            command_history: Vec::new(),
            history_index: None,
            status: None,
            cached_breadcrumb: "No selection".to_owned(),
            right_panel: RightPanelView::Hidden,
            right_scroll: 0,
            last_opened_chapter: None,
            show_floating_browser: false,
            floating_cursor: 0,
            floating_query: String::new(),
            floating_target: Focus::RightPanel,
            pending_delete: None,
            pending_paste: None,
            expanded_projects: HashSet::new(),
            expanded_notes: HashSet::new(),
            expanded_doms: HashSet::new(),
            expanded_chapters: HashSet::new(),
            sync_worker: None,
            sync_status: SyncStatus::Unauthenticated,
            update_rx: None,
            update_notice: None,
            update_notice_dismissed: false,
        };
        app.reload_tree()?;
        Ok(app)
    }

    pub fn repo(&self) -> &Repository {
        &self.repo
    }

    pub fn set_update_rx(&mut self, rx: std::sync::mpsc::Receiver<crate::update::UpdateNotice>) {
        self.update_rx = Some(rx);
    }

    /// Polls the background update check channel. Returns `true` if a new notice arrived.
    pub fn poll_update_notice(&mut self) -> bool {
        let Some(rx) = self.update_rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(notice) => {
                self.update_notice = Some(notice);
                self.update_notice_dismissed = false;
                self.update_rx = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.update_rx = None;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
        }
    }

    /// Attaches a remote storage backend and starts the non-blocking implicit auto-sync worker,
    /// immediately queueing an initial reconciliation pass.
    pub fn enable_remote_sync(&mut self, remote: Arc<dyn RemoteStorage>) {
        let root = self.repo.config().storage_root.clone();
        let initial_status = if remote.is_authenticated() {
            SyncStatus::Syncing
        } else {
            SyncStatus::Unauthenticated
        };
        let worker = AutoSyncWorker::spawn(root, remote);
        if initial_status == SyncStatus::Syncing {
            worker.trigger();
        }
        self.sync_status = initial_status;
        self.sync_worker = Some(worker);
    }

    /// Enqueues an implicit background sync pass if remote storage is configured.
    /// Safe no-op when unauthenticated or offline (local `$XDG_HOME/copinote` always succeeds).
    pub fn trigger_auto_sync(&self) {
        if let Some(worker) = &self.sync_worker {
            worker.trigger();
        }
    }

    /// Polls sync status updates from the background worker without blocking.
    pub fn poll_sync_status(&mut self) -> bool {
        let Some(worker) = &self.sync_worker else {
            return false;
        };
        let mut changed = false;
        while let Ok(status) = worker.rx.try_recv() {
            if self.sync_status != status {
                self.sync_status = status;
                changed = true;
            }
        }
        changed
    }

    pub fn set_picker(&mut self, picker: Picker) {
        self.picker = picker;
    }

    pub fn picker_protocol(&self) -> ProtocolType {
        self.picker.protocol_type()
    }

    pub fn picker_font_size(&self) -> (u16, u16) {
        self.picker.font_size()
    }

    pub fn tmux_passthrough(&self) -> bool {
        self.is_tmux
    }

    pub fn protocol_label(&self) -> &'static str {
        match self.picker.protocol_type() {
            ProtocolType::Kitty => "Kitty",
            ProtocolType::Sixel => "Sixel",
            ProtocolType::Iterm2 => "iTerm2",
            ProtocolType::Halfblocks => "Halfblocks",
        }
    }

    /// Drops the decoded full-page `composited_image` buffer while idle in read-only mode,
    /// leaving the already-encoded viewport frame on screen. Reloads automatically on scroll/zoom.
    pub fn release_idle_composited_image(&mut self) -> bool {
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return false;
        };
        if viewer.annotate.active || viewer.composited_image.is_none() {
            return false;
        }
        viewer.composited_image = None;
        crate::pdf::trim_heap();
        true
    }

    /// Rebuilds the viewport image (`FastSixel` for Sixel, `Protocol` otherwise)
    /// for `Fit-Width` (scrollable full-width slice).
    pub fn update_pdf_viewport_protocol(&mut self, area_cols: u16, area_rows: u16) {
        if area_cols == 0 || area_rows == 0 {
            return;
        }
        let area = Rect::new(0, 0, area_cols, area_rows);
        let (font_w, font_h) = self.picker.font_size();
        let vp_w = (area_cols as u32).saturating_mul(font_w.max(1) as u32);
        let vp_h = (area_rows as u32).saturating_mul(font_h.max(1) as u32);

        {
            let Some(viewer) = self.pdf_viewer.as_mut() else {
                return;
            };
            if viewer.display_mode != PdfDisplayMode::Image {
                return;
            }
            viewer.last_viewport = Some((area_cols, area_rows));
        }

        // Fit-Width: keep one decoded composited image for fast slice encoding.
        let has_composited = self
            .pdf_viewer
            .as_ref()
            .is_some_and(|v| v.composited_image.is_some());
        if !has_composited {
            self.load_current_composited_image();
        }
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return;
        };
        let Some(composited) = viewer.composited_image.as_ref() else {
            return;
        };
        let img_w = composited.width();
        let img_h = composited.height();
        if img_w == 0 || img_h == 0 || vp_w == 0 || vp_h == 0 {
            return;
        }

        let (cx, cy, cw, ch, max_y) = crop_fit_width_slice(
            img_w,
            img_h,
            vp_w,
            vp_h,
            viewer.zoom_pct,
            viewer.scroll_px,
        );
        viewer.scroll_px = cy;
        viewer.max_scroll_px = max_y;
        let slice_key = (cx, cy, cw, ch, viewer.current_page as u16, viewer.zoom_pct);
        if viewer.last_slice_key == Some(slice_key) && viewer.protocol.is_some() {
            return;
        }
        let cropped = composited.crop_imm(cx, cy, cw, ch);

        if let Some(img) = encode_page_image(&self.picker, cropped, area, self.is_tmux) {
            viewer.protocol = Some(img);
            viewer.protocol_key = None;
            viewer.last_slice_key = Some(slice_key);
            viewer.loading_page = false;
        }
    }

    pub fn set_file_picker(&mut self, file_picker: Arc<dyn FilePicker>) {
        self.file_picker = file_picker;
    }

    pub fn request_quit(&mut self) {
        self.record_current_chapter_save_point();
        if self.is_dirty() {
            self.mode = Mode::ConfirmQuit;
        } else {
            self.should_quit = true;
        }
    }

    /// Resolves an existing project slug from a slash-separated project path (`<parent>/<child>`),
    /// ignoring any trailing `/`. Returns `None` if any segment does not match an existing project.
    fn resolve_project_path(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let mut parent_slug: Option<String> = None;
        for seg in trimmed.split('/') {
            let seg = seg.trim();
            if seg.is_empty() {
                return None;
            }
            let seg_slug = slugify(seg).ok()?;
            let children = self.repo.list_child_projects(parent_slug.as_deref()).ok()?;
            let found = children
                .into_iter()
                .find(|p| p.slug == seg_slug || p.name.eq_ignore_ascii_case(seg))?;
            parent_slug = Some(found.slug);
        }
        parent_slug
    }

    /// Launches the external system file explorer/picker to select a PDF file, then imports/opens it.
    /// When `arg` matches an existing project path (`<project>/` or `<parent>/<child>/`), imports
    /// into that target project; otherwise treats `arg` as a filesystem start directory.
    pub fn pick_and_open_pdf(&mut self, arg: Option<&str>) {
        let (target_project, start_dir_arg) = match arg.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let as_path = PathBuf::from(raw);
                if as_path.is_dir() {
                    (self.active_project_slug(), Some(raw))
                } else if let Some(proj_slug) = self.resolve_project_path(raw) {
                    (Some(proj_slug), None)
                } else {
                    (self.active_project_slug(), Some(raw))
                }
            }
            None => (self.active_project_slug(), None),
        };

        let Some(project_slug) = target_project else {
            self.set_status(
                StatusLevel::Error,
                "Create or select a project first with /project <name>",
            );
            return;
        };

        let start_dir = start_dir_arg
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        if !start_dir.is_dir() {
            self.set_status(
                StatusLevel::Error,
                format!("Directory not found: {}", start_dir.display()),
            );
            return;
        }

        match self.file_picker.pick_pdf(&start_dir) {
            Ok(PickOutcome::Selected(path)) => {
                let path_str = path.display().to_string();
                self.import_pdf_to_project(&project_slug, &path_str);
            }
            Ok(PickOutcome::Cancelled) => {
                self.set_status(StatusLevel::Info, "PDF selection cancelled");
            }
            Ok(PickOutcome::OpenedExternalBrowser { tool, dir }) => {
                self.set_status(
                    StatusLevel::Info,
                    format!(
                        "Opened {tool} at {} — copy the PDF path and run /open <pdf-path>",
                        dir.display()
                    ),
                );
            }
            Ok(PickOutcome::Unavailable) => {
                self.set_status(
                    StatusLevel::Error,
                    "No external file explorer found (checked kdialog, zenity, dolphin, xdg-open); use /open <pdf-path>",
                );
            }
            Err(err) => self.set_status(StatusLevel::Error, err),
        }
    }

    pub fn has_dirty_pdf(&self) -> bool {
        self.pdf_viewer.as_ref().is_some_and(|v| v.dirty)
    }

    pub fn is_dirty(&self) -> bool {
        self.active_editor
            .as_ref()
            .is_some_and(RightEditor::is_dirty)
            || self.live_note.as_ref().is_some_and(|n| n.dirty)
            || self.has_dirty_pdf()
    }

    /// Loads the selected chapter/standalone note (or the open PDF's first chapter) into `live_note`
    /// when a PDF is open, without overwriting unsaved edits.
    pub fn sync_live_note(&mut self) {
        if !matches!(self.right_panel, RightPanelView::OpenDom { .. }) {
            return;
        }
        if self.live_note.as_ref().is_some_and(|n| n.dirty) {
            return;
        }

        let target: Option<(String, String, String)> = match self.selected_entity() {
            Some(EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            }) => Some((project_slug, dom_slug, rel_path)),
            Some(EntityRef::Note {
                project_slug,
                rel_path,
                ..
            }) => Some((project_slug, String::new(), rel_path)),
            _ => {
                if let Some(viewer) = self.pdf_viewer.as_ref()
                    && let Ok(dom) = self.repo.load_dom(&viewer.project_slug, &viewer.dom_slug)
                    && let Some(first_ch) = dom.chapters.first()
                {
                    Some((
                        viewer.project_slug.clone(),
                        viewer.dom_slug.clone(),
                        first_ch.clone(),
                    ))
                } else {
                    None
                }
            }
        };

        let Some((project_slug, dom_slug, rel_path)) = target else {
            return;
        };

        let already_same = self.live_note.as_ref().is_some_and(|n| {
            n.project_slug == project_slug && n.dom_slug == dom_slug && n.rel_path == rel_path
        });
        if already_same {
            return;
        }

        let loaded = if dom_slug.is_empty() {
            self.repo.load_note(&project_slug, &rel_path)
        } else {
            self.repo.load_chapter(&project_slug, &dom_slug, &rel_path)
        };
        if let Ok(content) = loaded {
            self.live_note = Some(ChapterEditor::new(project_slug, dom_slug, rel_path, &content));
        }
    }

    pub fn reload_live_note_if_clean(&mut self) {
        let Some(live) = self.live_note.as_ref() else {
            return;
        };
        if live.dirty {
            return;
        }
        let (p, d, r, prev_row) = (
            live.project_slug.clone(),
            live.dom_slug.clone(),
            live.rel_path.clone(),
            live.row,
        );
        let loaded = if d.is_empty() {
            self.repo.load_note(&p, &r)
        } else {
            self.repo.load_chapter(&p, &d, &r)
        };
        if let Ok(content) = loaded {
            let mut reloaded = ChapterEditor::new(p, d, r, &content);
            reloaded.row = prev_row.min(reloaded.lines.len().saturating_sub(1));
            self.live_note = Some(reloaded);
        }
    }

    pub fn save_live_note(&mut self) {
        let Some(mut note_ed) = self.live_note.clone() else {
            return;
        };
        let md = note_ed.to_markdown();
        let res = if note_ed.dom_slug.is_empty() {
            self.repo
                .save_note(&note_ed.project_slug, &note_ed.rel_path, &md)
        } else {
            self.repo.save_chapter(
                &note_ed.project_slug,
                &note_ed.dom_slug,
                &note_ed.rel_path,
                &md,
            )
        };
        match res {
            Ok(()) => {
                note_ed.dirty = false;
                self.live_note = Some(note_ed.clone());
                self.record_current_chapter_save_point();
                self.trigger_auto_sync();
                self.set_status(StatusLevel::Info, format!("Saved {}", note_ed.rel_path));
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    /// Creates a chapter/note file under a PDF (DOM) without overwriting an existing file.
    fn create_chapter_for_note(&mut self, project_slug: &str, dom_slug: &str, title: &str) {
        let slug = match slugify(title) {
            Ok(s) => s,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };
        let desired_rel = crate::domain::chapter::format_chapter_rel_path(&slug);
        if self
            .repo
            .chapter_path(project_slug, dom_slug, &desired_rel)
            .exists()
        {
            self.set_status(
                StatusLevel::Error,
                format!("Note '{desired_rel}' already exists under PDF '{dom_slug}'"),
            );
            return;
        }
        match self.repo.create_chapter(project_slug, dom_slug, title) {
            Ok(chapter) => {
                self.expand_project_ancestors(project_slug);
                self.expand_project(project_slug);
                self.expand_dom(project_slug, dom_slug);
                if let Err(err) = self.reload_tree() {
                    self.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                    return;
                }
                self.select_chapter(project_slug, dom_slug, &chapter.rel_path);
                self.trigger_auto_sync();
                self.set_status(
                    StatusLevel::Info,
                    format!("Created note {}", chapter.rel_path),
                );
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    /// Creates a standalone note under the active project, nests a child note under the selected
    /// note, attaches a note/chapter under the selected PDF (DOM), or resolves an explicit
    /// slash-separated path (`<project>/[.../<parent-note|pdf>/]<title>`).
    pub fn create_note(&mut self, raw: &str) {
        let (project_slug, parent_rel, title) = if raw.contains('/') {
            let segments: Vec<&str> = raw.split('/').map(str::trim).collect();
            if segments.len() < 2 || segments.iter().any(|s| s.is_empty()) {
                self.set_status(
                    StatusLevel::Error,
                    format!("Invalid note path: '{raw}' (expected <project>/<title> or <title>)"),
                );
                return;
            }
            let (ancestors, leaf) = segments.split_at(segments.len() - 1);
            let mut cur_project: Option<String> = None;
            let mut cur_note_rel: Option<String> = None;
            let mut cur_dom_slug: Option<String> = None;
            for seg in ancestors {
                let seg_slug = match slugify(seg) {
                    Ok(s) => s,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return;
                    }
                };
                if cur_dom_slug.is_some() {
                    self.set_status(
                        StatusLevel::Error,
                        format!("Cannot nest under PDF segment '{seg}' in '{raw}'"),
                    );
                    return;
                }
                if cur_note_rel.is_none() {
                    let children = self
                        .repo
                        .list_child_projects(cur_project.as_deref())
                        .unwrap_or_default();
                    if let Some(proj) = children
                        .into_iter()
                        .find(|p| p.slug == seg_slug || p.name.eq_ignore_ascii_case(seg))
                    {
                        cur_project = Some(proj.slug);
                        continue;
                    }
                }
                let Some(ref proj_slug) = cur_project else {
                    self.set_status(
                        StatusLevel::Error,
                        format!("Project '{seg}' not found in '{raw}'"),
                    );
                    return;
                };
                let candidate_rel = match cur_note_rel.as_deref() {
                    None => format!("{}/{}.md", crate::config::NOTES_DIR_NAME, seg_slug),
                    Some(parent) => format!(
                        "{}/{}.md",
                        crate::domain::note::note_child_dir_rel(parent),
                        seg_slug
                    ),
                };
                if self.repo.note_path(proj_slug, &candidate_rel).exists() {
                    cur_note_rel = Some(candidate_rel);
                    continue;
                }
                if cur_note_rel.is_none()
                    && let Ok(doms) = self.repo.list_doms(proj_slug)
                    && let Some(dom) = doms
                        .into_iter()
                        .find(|d| d.slug == seg_slug || d.title.eq_ignore_ascii_case(seg))
                {
                    cur_dom_slug = Some(dom.slug);
                    continue;
                }
                self.set_status(
                    StatusLevel::Error,
                    format!("Parent '{seg}' not found under '{proj_slug}' in '{raw}'"),
                );
                return;
            }
            let Some(proj_slug) = cur_project else {
                self.set_status(
                    StatusLevel::Error,
                    format!("Specify a project before the note title in '{raw}'"),
                );
                return;
            };
            if let Some(dom_slug) = cur_dom_slug {
                self.create_chapter_for_note(&proj_slug, &dom_slug, leaf[0]);
                return;
            }
            (proj_slug, cur_note_rel, leaf[0].to_owned())
        } else {
            match self.selected_entity() {
                Some(EntityRef::Project { slug, .. }) => (slug, None, raw.to_owned()),
                Some(EntityRef::Note {
                    project_slug,
                    rel_path,
                    ..
                }) => (project_slug, Some(rel_path), raw.to_owned()),
                Some(EntityRef::Pdf {
                    project_slug,
                    dom_slug,
                    ..
                })
                | Some(EntityRef::Dom {
                    project_slug,
                    slug: dom_slug,
                    ..
                })
                | Some(EntityRef::Chapter {
                    project_slug,
                    dom_slug,
                    ..
                }) => {
                    self.create_chapter_for_note(&project_slug, &dom_slug, raw);
                    return;
                }
                _ if self.is_focus_mode() => {
                    if let Some((project_slug, dom_slug)) = self
                        .pdf_viewer
                        .as_ref()
                        .map(|v| (v.project_slug.clone(), v.dom_slug.clone()))
                    {
                        self.create_chapter_for_note(&project_slug, &dom_slug, raw);
                        return;
                    }
                    self.set_status(
                        StatusLevel::Error,
                        "Select a project, PDF, or note before running /note",
                    );
                    return;
                }
                _ => {
                    self.set_status(
                        StatusLevel::Error,
                        "Select a project, PDF, or note before running /note",
                    );
                    return;
                }
            }
        };

        match self
            .repo
            .create_note(&project_slug, parent_rel.as_deref(), &title)
        {
            Ok(note) => {
                self.expand_project_ancestors(&project_slug);
                self.expand_project(&project_slug);
                if let Some(parent) = parent_rel {
                    self.expanded_notes.insert((project_slug.clone(), parent));
                }
                if let Err(err) = self.reload_tree() {
                    self.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                    return;
                }
                self.select_note(&project_slug, &note.rel_path);
                self.trigger_auto_sync();
                self.set_status(
                    StatusLevel::Info,
                    format!("Created note {}", note.rel_path),
                );
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    pub fn select_note(&mut self, project_slug: &str, rel_path: &str) {
        if let Some(idx) = self.nodes.iter().position(|n| {
            matches!(
                &n.entity,
                EntityRef::Note {
                    project_slug: p,
                    rel_path: r,
                    ..
                } if p == project_slug && r == rel_path
            )
        }) {
            self.cursor = idx;
            self.refresh_preview();
        }
    }

    /// Universal `/edit` command: enters PDF annotate mode for the open PDF viewer, or queues
    /// launching the external editor (`$EDITOR`, fallback `vim`) for the selected note/chapter.
    pub fn edit_selected_entity(&mut self) {
        if self.focus == Focus::RightPanel
            && let RightPanelView::OpenDom {
                project_slug,
                dom_slug,
            } = self.right_panel.clone()
        {
            self.enter_pdf_annotate_mode(project_slug, dom_slug);
            return;
        }

        if self.focus == Focus::LiveNote
            && self.is_focus_mode()
            && !self.is_editing_in_focus_mode()
        {
            if let Some(live) = self.live_note.clone() {
                let is_note = live.dom_slug.is_empty();
                let path = if is_note {
                    self.repo.note_path(&live.project_slug, &live.rel_path)
                } else {
                    self.repo
                        .chapter_path(&live.project_slug, &live.dom_slug, &live.rel_path)
                };
                if !path.exists() {
                    self.set_status(
                        StatusLevel::Error,
                        format!("File not found: {}", path.display()),
                    );
                    return;
                }
                self.pending_external_edit = Some(ExternalEditRequest {
                    path,
                    project_slug: live.project_slug,
                    dom_slug: live.dom_slug,
                    rel_path: live.rel_path,
                    line: Some(live.row + 1),
                });
                return;
            }
        }

        let Some(entity) = self.selected_entity() else {
            self.set_status(StatusLevel::Error, "No entity selected to edit");
            return;
        };

        match entity {
            EntityRef::Project { .. } | EntityRef::Dom { .. } => {
                self.set_status(
                    StatusLevel::Error,
                    "i (edit) is effective for notes and PDFs",
                );
            }
            EntityRef::Note {
                project_slug,
                rel_path,
                ..
            } => {
                let path = self.repo.note_path(&project_slug, &rel_path);
                if !path.exists() {
                    self.set_status(
                        StatusLevel::Error,
                        format!("Note not found: {}", path.display()),
                    );
                    return;
                }
                self.pending_external_edit = Some(ExternalEditRequest {
                    path,
                    project_slug,
                    dom_slug: String::new(),
                    rel_path,
                    line: None,
                });
            }
            EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            } => {
                let path = self.repo.chapter_path(&project_slug, &dom_slug, &rel_path);
                if !path.exists() {
                    self.set_status(
                        StatusLevel::Error,
                        format!("Chapter not found: {}", path.display()),
                    );
                    return;
                }
                self.pending_external_edit = Some(ExternalEditRequest {
                    path,
                    project_slug,
                    dom_slug,
                    rel_path,
                    line: None,
                });
            }
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            } => {
                self.enter_pdf_annotate_mode(project_slug, dom_slug);
            }
        }
    }

    /// Spawns `$EDITOR` (default `vim`) inside the right panel PTY.
    pub fn start_pty_editor(
        &mut self,
        req: ExternalEditRequest,
        rows: u16,
        cols: u16,
    ) -> std::result::Result<(), String> {
        let pty = crate::pty_editor::PtyEditor::spawn(req, rows, cols)?;
        if !matches!(self.right_panel, RightPanelView::Edit) {
            self.prev_right_panel = Some(self.right_panel.clone());
        }
        self.pty_editor = Some(pty);
        self.right_panel = RightPanelView::Edit;
        self.focus = Focus::RightPanel;
        Ok(())
    }

    /// Polls the embedded right-panel PTY editor. Returns `true` when redraw is needed.
    pub fn poll_pty_editor(&mut self) -> bool {
        let Some(pty) = self.pty_editor.as_mut() else {
            return false;
        };
        let (dirty, exited) = pty.poll();
        if exited {
            if let Some(finished) = self.pty_editor.take() {
                let req = finished.req.clone();
                drop(finished);
                self.finish_external_edit(&req);
                let restore = self.prev_right_panel.take().unwrap_or(RightPanelView::Hidden);
                self.right_panel = restore;
                self.focus = if self.is_note_in_left_panel() {
                    Focus::LiveNote
                } else {
                    Focus::Browser
                };
            }
            return true;
        }
        dirty
    }

    /// Reloads state and triggers auto-sync after an external editor process exits.
    pub fn finish_external_edit(&mut self, req: &ExternalEditRequest) {
        let is_note = req.dom_slug.is_empty();
        let loaded = if is_note {
            self.repo.load_note(&req.project_slug, &req.rel_path)
        } else {
            self.repo
                .load_chapter(&req.project_slug, &req.dom_slug, &req.rel_path)
        };
        if let Ok(content) = loaded {
            let matches_live = self.live_note.as_ref().is_some_and(|l| {
                l.project_slug == req.project_slug
                    && l.dom_slug == req.dom_slug
                    && l.rel_path == req.rel_path
            });
            if matches_live {
                let prev_row = self.live_note.as_ref().map(|l| l.row).unwrap_or(0);
                let mut refreshed = ChapterEditor::new(
                    req.project_slug.clone(),
                    req.dom_slug.clone(),
                    req.rel_path.clone(),
                    &content,
                );
                refreshed.row = prev_row.min(refreshed.lines.len().saturating_sub(1));
                self.live_note = Some(refreshed);
            }
        }
        let _ = self.reload_tree();
        if self.is_focus_mode() {
            self.record_current_chapter_save_point();
        }
        self.refresh_preview();
        self.trigger_auto_sync();
    }

    fn enter_pdf_annotate_mode(&mut self, project_slug: String, dom_slug: String) {
        let already_open = matches!(self.right_panel, RightPanelView::OpenDom { .. })
            && self
                .pdf_viewer
                .as_ref()
                .is_some_and(|v| v.project_slug == project_slug && v.dom_slug == dom_slug);
        if !already_open {
            self.open_dom_pdf(&project_slug, &dom_slug);
        }
        self.ensure_current_page_bboxes();
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            if viewer.current_page_is_scanned() {
                self.set_status(
                    StatusLevel::Error,
                    "Scanned PDF (no text layer): text-snapped underlining unavailable",
                );
                return;
            }
            viewer.annotate.active = true;
            viewer.display_mode = PdfDisplayMode::Image;
            viewer.last_slice_key = None;
            if let Some(page) = viewer.current_bboxes.as_ref() {
                viewer.annotate.clamp(page);
                if viewer.max_scroll_px > 0
                    && let Some(img) = viewer.composited_image.as_ref()
                    && img.height() > 0
                {
                    let img_h = img.height();
                    let vp_h = img_h.saturating_sub(viewer.max_scroll_px);
                    let scroll = viewer.scroll_px.min(viewer.max_scroll_px);
                    let vp_y0 = scroll as f64 / img_h as f64;
                    let vp_y1 = scroll.saturating_add(vp_h) as f64 / img_h as f64;
                    viewer.annotate.ensure_cursor_in_viewport(page, vp_y0, vp_y1);
                }
            }
        }
        self.right_panel = RightPanelView::OpenDom {
            project_slug,
            dom_slug,
        };
        self.reload_pdf_page_image();
        self.focus_right_panel();
        self.set_status(
            StatusLevel::Info,
            "EDIT [PDF Annotate]: h/j/k/l move, v range, u underline, c cite",
        );
    }

    pub fn save_active_editor(&mut self) {
        if self.focus == Focus::LiveNote
            && self.live_note.is_some()
            && !self.is_editing_in_focus_mode()
        {
            self.save_live_note();
            return;
        }
        if self.has_dirty_pdf()
            && !(self.focus == Focus::LiveNote && self.is_editing_in_focus_mode())
            && (matches!(self.right_panel, RightPanelView::OpenDom { .. })
                || self.active_editor.is_none())
        {
            self.save_pending_pdf_annotations();
            return;
        }
        if self.live_note.as_ref().is_some_and(|n| n.dirty) && self.active_editor.is_none() {
            self.save_live_note();
            return;
        }

        let Some(editor) = self.active_editor.clone() else {
            if self.pdf_viewer.is_some() {
                self.set_status(StatusLevel::Info, "PDF annotations already saved");
            } else {
                self.set_status(StatusLevel::Info, "No active editor to save");
            }
            return;
        };

        match editor {
            RightEditor::Project(proj_ed) => {
                let mut project = match self.repo.load_project(&proj_ed.original_slug) {
                    Ok(p) => p,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return;
                    }
                };
                if let Err(err) = proj_ed.apply_to_project(&mut project) {
                    self.set_status(StatusLevel::Error, err.to_string());
                    return;
                }
                match self.repo.update_project(&proj_ed.original_slug, project) {
                    Ok(saved) => {
                        if proj_ed.original_slug != saved.slug {
                            if self.expanded_projects.remove(&proj_ed.original_slug) {
                                self.expanded_projects.insert(saved.slug.clone());
                            }
                            let updated_doms: HashSet<(String, String)> = self
                                .expanded_doms
                                .drain()
                                .map(|(p, d)| {
                                    if p == proj_ed.original_slug {
                                        (saved.slug.clone(), d)
                                    } else {
                                        (p, d)
                                    }
                                })
                                .collect();
                            self.expanded_doms = updated_doms;
                        }
                        self.active_editor = Some(RightEditor::Project(ProjectEditor::from_project(&saved)));
                        let _ = self.reload_tree();
                        self.select_project(&saved.slug);
                        self.set_status(StatusLevel::Info, format!("Saved project '{}'", saved.name));
                    }
                    Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
                }
            }
            RightEditor::Dom(dom_ed) => {
                let mut dom = match self
                    .repo
                    .load_dom(&dom_ed.project_slug, &dom_ed.original_slug)
                {
                    Ok(d) => d,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return;
                    }
                };
                if let Err(err) = dom.rename(&dom_ed.title) {
                    self.set_status(StatusLevel::Error, err.to_string());
                    return;
                }
                dom.chapters = dom_ed.chapters.clone();
                match self
                    .repo
                    .update_dom(&dom_ed.project_slug, &dom_ed.original_slug, dom)
                {
                    Ok(saved) => {
                        if dom_ed.original_slug != saved.slug
                            && self
                                .expanded_doms
                                .remove(&(dom_ed.project_slug.clone(), dom_ed.original_slug.clone()))
                        {
                            self.expanded_doms
                                .insert((dom_ed.project_slug.clone(), saved.slug.clone()));
                        }
                        self.active_editor = Some(RightEditor::Dom(DomEditor::new(
                            dom_ed.project_slug.clone(),
                            saved.slug.clone(),
                            saved.title.clone(),
                            saved.chapters.clone(),
                        )));
                        let _ = self.reload_tree();
                        self.set_status(StatusLevel::Info, format!("Saved DOM '{}'", saved.title));
                    }
                    Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
                }
            }
            RightEditor::Chapter(mut ch_ed) => {
                let md = ch_ed.to_markdown();
                match self
                    .repo
                    .save_chapter(&ch_ed.project_slug, &ch_ed.dom_slug, &ch_ed.rel_path, &md)
                {
                    Ok(()) => {
                        ch_ed.dirty = false;
                        self.active_editor = Some(RightEditor::Chapter(ch_ed.clone()));
                        self.record_current_chapter_save_point();
                        self.trigger_auto_sync();
                        self.refresh_preview();
                        self.set_status(StatusLevel::Info, format!("Saved {}", ch_ed.rel_path));
                    }
                    Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
                }
            }
            RightEditor::Note(mut note_ed) => {
                let md = note_ed.to_markdown();
                match self
                    .repo
                    .save_note(&note_ed.project_slug, &note_ed.rel_path, &md)
                {
                    Ok(()) => {
                        note_ed.dirty = false;
                        self.active_editor = Some(RightEditor::Note(note_ed.clone()));
                        self.trigger_auto_sync();
                        self.refresh_preview();
                        self.set_status(StatusLevel::Info, format!("Saved {}", note_ed.rel_path));
                    }
                    Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
                }
            }
        }
    }

    /// Commits staged in-memory PDF underlines to `annotations.json` and appends links to owning chapters.
    pub fn save_pending_pdf_annotations(&mut self) {
        let Some((project_slug, dom_slug, pending)) = self.pdf_viewer.as_ref().and_then(|v| {
            v.pending_annotations
                .clone()
                .map(|p| (v.project_slug.clone(), v.dom_slug.clone(), p))
        }) else {
            self.set_status(StatusLevel::Info, "No unsaved PDF annotations");
            return;
        };

        let previous = self
            .repo
            .load_annotations(&project_slug, &dom_slug)
            .ok();
        let pending_ids: HashSet<&str> = pending
            .underlines
            .iter()
            .map(|u| u.id.as_str())
            .collect();
        let removed_underlines: Vec<Underline> = previous
            .map(|p| {
                p.underlines
                    .into_iter()
                    .filter(|u| !pending_ids.contains(u.id.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        if let Err(err) = self
            .repo
            .save_annotations(&project_slug, &dom_slug, &pending)
        {
            self.set_status(StatusLevel::Error, format!("Failed to save annotations: {err}"));
            return;
        }

        if !removed_underlines.is_empty()
            && let Ok(dom) = self.repo.load_dom(&project_slug, &dom_slug)
        {
            for rel_path in &dom.chapters {
                let Ok(mut content) = self.repo.load_chapter(&project_slug, &dom_slug, rel_path)
                else {
                    continue;
                };
                let mut changed = false;
                for ul in &removed_underlines {
                    let (updated, count) = remove_underline_references(&content, &ul.id);
                    if count > 0 {
                        content = updated;
                        changed = true;
                    } else if !ul.quote.trim().is_empty() {
                        let (updated, q_count) = remove_underline_quote(&content, &ul.quote);
                        if q_count > 0 {
                            content = updated;
                            changed = true;
                        }
                    }
                }
                if changed {
                    let _ = self.repo.save_chapter(&project_slug, &dom_slug, rel_path, &content);
                }
            }
        }

        let mut append_err: Option<String> = None;
        for ul in &pending.underlines {
            if let Some(rel) = ul.chapter.as_deref()
                && let Err(err) =
                    self.append_underline_to_chapter_if_missing(&project_slug, &dom_slug, rel, ul)
            {
                append_err = Some(err);
            }
        }

        if let Some(v) = self.pdf_viewer.as_mut() {
            v.pending_annotations = None;
            v.dirty = false;
            v.annotations_rev = v.annotations_rev.wrapping_add(1);
            v.invalidate_protocol_cache();
        }
        self.reload_live_note_if_clean();
        self.record_current_chapter_save_point();
        self.trigger_auto_sync();
        self.refresh_preview();
        if let Some(err) = append_err {
            self.set_status(
                StatusLevel::Error,
                format!("Saved annotations but failed to link chapter: {err}"),
            );
        } else {
            self.set_status(StatusLevel::Info, "Saved PDF annotations");
        }
    }

    pub fn pending_delete_for_active_underline(&self) -> Option<PendingDelete> {
        let viewer = self.pdf_viewer.as_ref()?;
        if !viewer.annotate.active || self.focus != Focus::RightPanel {
            return None;
        }
        let ul_id = viewer.annotate.active_underline_id.clone()?;
        let ref_count: usize = self
            .repo
            .find_underline_references(&viewer.project_slug, &viewer.dom_slug, &ul_id)
            .ok()?
            .into_iter()
            .map(|(_, c)| c)
            .sum();
        Some(PendingDelete::for_underline(
            viewer.project_slug.clone(),
            viewer.dom_slug.clone(),
            ul_id,
            ref_count,
        ))
    }

    /// Creates or activates an underline for the current word cursor / visual selection in PDF annotate mode.
    /// Finds the chapter owning `page` using each chapter's YAML `page:` frontmatter:
    /// picks the latest chapter with `chapter_page <= page`, falling back to the first
    /// chapter (or last chapter if none declare frontmatter).
    fn find_chapter_for_page(
        &self,
        project_slug: &str,
        dom_slug: &str,
        page: usize,
    ) -> Option<String> {
        let dom = self.repo.load_dom(project_slug, dom_slug).ok()?;
        if dom.chapters.is_empty() {
            return None;
        }
        let mut best: Option<(usize, &str)> = None;
        let mut any_frontmatter = false;
        for rel in &dom.chapters {
            if let Ok(md) = self.repo.load_chapter(project_slug, dom_slug, rel)
                && let Some(ch_page) = crate::domain::parse_chapter_frontmatter_page(&md)
            {
                any_frontmatter = true;
                if ch_page <= page && best.is_none_or(|(bp, _)| ch_page >= bp) {
                    best = Some((ch_page, rel.as_str()));
                }
            }
        }
        if let Some((_, rel)) = best {
            Some(rel.to_owned())
        } else if any_frontmatter {
            dom.chapters.first().cloned()
        } else {
            dom.chapters.last().cloned()
        }
    }

    /// Appends `ul`'s blockquote to `chapter_rel` unless that quote/ID is already referenced in
    /// the file. Returns `Ok(true)` if appended.
    fn append_underline_to_chapter_if_missing(
        &self,
        project_slug: &str,
        dom_slug: &str,
        chapter_rel: &str,
        ul: &Underline,
    ) -> std::result::Result<bool, String> {
        let mut content = self
            .repo
            .load_chapter(project_slug, dom_slug, chapter_rel)
            .map_err(|e| e.to_string())?;
        let needle = format!("copinote://ul/{})", ul.id);
        if content.contains(&needle) || contains_underline_quote(&content, &ul.quote) {
            return Ok(false);
        }
        if !content.ends_with('\n') {
            content.push('\n');
        }
        content.push('\n');
        content.push_str(&format_underline_quote(ul.page, &ul.id, &ul.quote));
        self.repo
            .save_chapter(project_slug, dom_slug, chapter_rel, &content)
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn underline_selection(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return;
        };
        if !viewer.annotate.active {
            return;
        }
        let Some(page_bboxes) = viewer.current_page_bboxes() else {
            self.set_status(StatusLevel::Error, "No text layout available for this page");
            return;
        };
        let (rects, quote) = viewer.annotate.selection_rects_and_quote(page_bboxes);
        if rects.is_empty() || quote.is_empty() {
            self.set_status(StatusLevel::Error, "No text selected to underline");
            return;
        }

        let project_slug = viewer.project_slug.clone();
        let dom_slug = viewer.dom_slug.clone();
        let page_num = viewer.current_page;
        let chapter_ref = self.find_chapter_for_page(&project_slug, &dom_slug, page_num);

        let ul = match Underline::new(page_num, rects, quote.clone(), "red", chapter_ref.clone())
        {
            Ok(u) => u,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };

        let mut staged = viewer
            .pending_annotations
            .clone()
            .or_else(|| self.repo.load_annotations(&project_slug, &dom_slug).ok())
            .unwrap_or_else(|| crate::domain::AnnotationsFile::new(String::new()));
        let saved_id = ul.id.clone();
        staged.add(ul);

        if let Some(v) = self.pdf_viewer.as_mut() {
            v.pending_annotations = Some(staged);
            v.dirty = true;
            v.annotations_rev = v.annotations_rev.wrapping_add(1);
            v.annotate.active_underline_id = Some(saved_id.clone());
            v.annotate.visual_anchor = None;
            v.invalidate_protocol_cache();
        }
        self.reload_pdf_page_image();
        self.refresh_preview();
        if let Some(rel) = chapter_ref {
            self.set_status(
                StatusLevel::Info,
                format!("Staged underline \"{quote}\" -> {rel} (:w to save)"),
            );
        } else {
            self.set_status(
                StatusLevel::Info,
                format!("Staged underline \"{quote}\" ({saved_id}, :w to save)"),
            );
        }
    }

    /// PDF Visual-mode undo (`d`): stages removal of any annotations on the current page
    /// overlapping the active visual selection. Changes persist on `:w` (or discard on `:q!`).
    pub fn remove_underlines_in_selection(&mut self) {
        let (project_slug, dom_slug, page_num, sel_rects, existing_pending) = {
            let Some(viewer) = self.pdf_viewer.as_ref() else {
                return;
            };
            if !viewer.annotate.active || viewer.annotate.visual_anchor.is_none() {
                return;
            }
            let Some(page_bboxes) = viewer.current_page_bboxes() else {
                self.set_status(StatusLevel::Error, "No text layout available for this page");
                return;
            };
            let (rects, _) = viewer.annotate.selection_rects_and_quote(page_bboxes);
            (
                viewer.project_slug.clone(),
                viewer.dom_slug.clone(),
                viewer.current_page,
                rects,
                viewer.pending_annotations.clone(),
            )
        };

        if sel_rects.is_empty() {
            if let Some(viewer) = self.pdf_viewer.as_mut() {
                viewer.annotate.visual_anchor = None;
            }
            self.reload_pdf_page_image();
            return;
        }

        let mut annotations = match existing_pending {
            Some(p) => p,
            None => match self.repo.load_annotations(&project_slug, &dom_slug) {
                Ok(a) => a,
                Err(err) => {
                    self.set_status(StatusLevel::Error, err.to_string());
                    return;
                }
            },
        };

        let overlaps = |a: NormalizedRect, b: NormalizedRect| -> bool {
            const Y_PAD: f64 = 0.015;
            a.x0 <= b.x1 && a.x1 >= b.x0 && (a.y0 - Y_PAD) <= b.y1 && (a.y1 + Y_PAD) >= b.y0
        };

        let mut removed_ids = HashSet::new();
        annotations.underlines.retain(|ul| {
            if ul.page != page_num {
                return true;
            }
            let hit = ul
                .rects
                .iter()
                .any(|ur| sel_rects.iter().any(|sr| overlaps(*ur, *sr)));
            if hit {
                removed_ids.insert(ul.id.clone());
                false
            } else {
                true
            }
        });

        let removed_count = removed_ids.len();
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.annotate.visual_anchor = None;
            if removed_count > 0 {
                if viewer
                    .annotate
                    .active_underline_id
                    .as_deref()
                    .is_some_and(|id| removed_ids.contains(id))
                {
                    viewer.annotate.active_underline_id = None;
                }
                viewer.pending_annotations = Some(annotations);
                viewer.dirty = true;
                viewer.annotations_rev = viewer.annotations_rev.wrapping_add(1);
                viewer.invalidate_protocol_cache();
            }
        }
        self.reload_pdf_page_image();
        if removed_count > 0 {
            self.set_status(
                StatusLevel::Info,
                format!("Removed {removed_count} annotation(s) (:w to save)"),
            );
        }
    }

    /// Appends the active underline quote and `copinote://ul/<id>` link to the chapter owning
    /// the underline's page (no-op if already linked).
    pub fn cite_active_underline_to_chapter(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return;
        };
        let Some(ul_id) = viewer.annotate.active_underline_id.clone() else {
            self.set_status(
                StatusLevel::Error,
                "Create or select an underline first (press u)",
            );
            return;
        };

        let project_slug = viewer.project_slug.clone();
        let dom_slug = viewer.dom_slug.clone();
        let annotations = match viewer
            .pending_annotations
            .clone()
            .map(Ok)
            .unwrap_or_else(|| self.repo.load_annotations(&project_slug, &dom_slug))
        {
            Ok(a) => a,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };
        let Some(ul) = annotations.find(&ul_id) else {
            self.set_status(StatusLevel::Error, format!("Underline not found: {ul_id}"));
            return;
        };

        let Some(chapter_rel) = self.find_chapter_for_page(&project_slug, &dom_slug, ul.page) else {
            self.set_status(
                StatusLevel::Error,
                "No chapter exists yet — create one with /chapter <title>",
            );
            return;
        };

        match self.append_underline_to_chapter_if_missing(
            &project_slug,
            &dom_slug,
            &chapter_rel,
            ul,
        ) {
            Ok(true) => {
                self.refresh_preview();
                self.set_status(
                    StatusLevel::Info,
                    format!("Cited {} in {chapter_rel}", ul.id),
                );
            }
            Ok(false) => {
                self.set_status(
                    StatusLevel::Info,
                    format!("Already cited {} in {chapter_rel}", ul.id),
                );
            }
            Err(err) => {
                self.set_status(StatusLevel::Error, err);
            }
        }
    }

    /// Matches a blockquote line against `annotations.json` quotes for two-way jump fallback
    /// when no legacy `copinote://ul/<id>` link line is present.
    fn find_underline_id_for_line(
        &self,
        project_slug: &str,
        dom_slug: &str,
        line: &str,
    ) -> Option<String> {
        if !line.trim_start().starts_with('>') {
            return None;
        }
        let target = normalize_blockquote_text(line);
        if target.is_empty() {
            return None;
        }
        let annotations = self.repo.load_annotations(project_slug, dom_slug).ok()?;
        annotations
            .underlines
            .iter()
            .find(|ul| {
                let norm = normalize_blockquote_text(&ul.quote);
                norm == target
                    || ul
                        .quote
                        .lines()
                        .any(|ql| normalize_blockquote_text(ql) == target)
            })
            .map(|ul| ul.id.clone())
    }

    /// Two-way navigation: jumps from a `copinote://ul/<id>` link to the PDF page and highlights it.
    pub fn jump_to_underline(&mut self, project_slug: &str, dom_slug: &str, underline_id: &str) {
        let annotations = match self.repo.load_annotations(project_slug, dom_slug) {
            Ok(a) => a,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };
        let Some(ul) = annotations.find(underline_id) else {
            self.set_status(
                StatusLevel::Error,
                format!("Stale underline link: {underline_id} not found"),
            );
            return;
        };
        let target_page = ul.page;
        self.open_dom_pdf(project_slug, dom_slug);
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.current_page = target_page.clamp(1, viewer.page_count.max(1));
            viewer.annotate.active_underline_id = Some(underline_id.to_owned());
            viewer.invalidate_protocol_cache();
            viewer.current_bboxes = None;
        }
        self.reload_pdf_page_image();
        self.set_status(
            StatusLevel::Info,
            format!("Jumped to underline {underline_id} on page {target_page}"),
        );
    }

    pub fn active_project_slug(&self) -> Option<String> {
        match self.selected_entity() {
            Some(EntityRef::Project { slug, .. }) => Some(slug),
            Some(EntityRef::Note { project_slug, .. })
            | Some(EntityRef::Dom { project_slug, .. })
            | Some(EntityRef::Pdf { project_slug, .. })
            | Some(EntityRef::Chapter { project_slug, .. }) => Some(project_slug),
            None => {
                let projects = self.repo.list_projects().ok()?;
                if projects.len() == 1 {
                    Some(projects[0].slug.clone())
                } else {
                    None
                }
            }
        }
    }

    /// Opens a PDF file into a DOM (reusing an existing DOM with matching SHA-256)
    /// and displays page 1 in the right-panel read-only PDF viewer.
    /// Imports a PDF into a DOM (extracting outline chapters when present) without opening
    /// the right-panel PDF viewer. Returns `(project_slug, dom_slug, created_chapter_count)`.
    pub fn import_pdf_to_dom(&mut self, raw_path: &str) -> Option<(String, String, usize)> {
        let Some(project_slug) = self.active_project_slug() else {
            self.set_status(
                StatusLevel::Error,
                "Create or select a project first with /project <name>",
            );
            return None;
        };
        self.import_pdf_to_project(&project_slug, raw_path)
    }

    /// Imports a PDF into the specified target project (extracting outline chapters when present)
    /// without opening the right-panel PDF viewer.
    pub fn import_pdf_to_project(
        &mut self,
        project_slug: &str,
        raw_path: &str,
    ) -> Option<(String, String, usize)> {
        let project_slug = project_slug.to_owned();
        let source_path = PathBuf::from(raw_path);
        if !source_path.exists() {
            self.set_status(
                StatusLevel::Error,
                format!("PDF file not found: {}", source_path.display()),
            );
            return None;
        }
        let is_pdf = source_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        if !is_pdf {
            self.set_status(
                StatusLevel::Error,
                format!("Expected a .pdf file: {}", source_path.display()),
            );
            return None;
        }

        let sha256 = match storage_fs::sha256_file(&source_path) {
            Ok(h) => h,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return None;
            }
        };

        let dom = match self.repo.find_dom_by_pdf_sha256(&project_slug, &sha256) {
            Ok(Some(existing)) => existing,
            Ok(None) => {
                let page_count = match self.pdf_backend.page_count(&source_path) {
                    Ok(n) => n,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return None;
                    }
                };
                let title = source_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Untitled Document");
                match self
                    .repo
                    .create_dom_from_pdf(&project_slug, title, &source_path, page_count)
                {
                    Ok(created) => created,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return None;
                    }
                }
            }
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return None;
            }
        };

        // Auto-parse PDF into structured chapter `.md` files (idempotent: keeps existing chapters).
        let created_count = self.auto_parse_pdf_chapters(&project_slug, &dom.slug);

        self.expand_project_ancestors(&project_slug);
        self.expand_project(&project_slug);
        self.expand_dom(&project_slug, &dom.slug);
        let _ = self.reload_tree();
        self.select_pdf(&project_slug, &dom.slug);
        if created_count > 0 {
            self.set_status(
                StatusLevel::Info,
                format!(
                    "Extracted '{}' ({created_count} chapters created). Run /open to view.",
                    dom.title
                ),
            );
        } else {
            self.set_status(
                StatusLevel::Info,
                format!("Extracted '{}'. Run /open to view.", dom.title),
            );
        }
        Some((project_slug, dom.slug, created_count))
    }

    /// Auto-parses a DOM's PDF into separate structured chapter Markdown files
    /// (`chapters/NN-<slug>.md`) organized by sections, subsections, and paragraphs.
    /// Existing chapters in `dom.toml` matching a section slug are never overwritten.
    /// When a PDF has no outline bookmarks and no chapters exist yet, creates a single
    /// fallback chapter covering pages `1..=page_count`.
    fn ensure_dom_chapters(&self, project_slug: &str, dom_slug: &str) -> usize {
        let Ok(dom) = self.repo.load_dom(project_slug, dom_slug) else {
            return 0;
        };
        let pdf_path = self.repo.dom_pdf_path(project_slug, &dom);
        let cache_dir = self.repo.dom_cache_dir(project_slug, dom_slug);
        let page_count = if dom.page_count > 0 {
            dom.page_count
        } else {
            self.pdf_backend.page_count(&pdf_path).unwrap_or(1).max(1)
        };

        let outline = get_or_extract_outline(self.pdf_backend.as_ref(), &pdf_path, &cache_dir)
            .unwrap_or_default();

        let has_outline = !outline.is_empty();
        let sections: Vec<ChapterSection> = if has_outline {
            extract_chapter_entries(&outline)
        } else if dom.chapters.is_empty() {
            vec![ChapterSection {
                title: "main".to_owned(),
                page: 1,
                children: Vec::new(),
            }]
        } else {
            Vec::new()
        };

        let mut existing_slugs: HashSet<String> = dom
            .chapters
            .iter()
            .filter_map(|rel| chapter_rel_slug(rel))
            .collect();

        // Flatten recursive outline sections into separate nested chapter note entries.
        struct FlatChapterNode {
            slug_key: String,
            rel_path: String,
            title: String,
            page: usize,
        }
        fn flatten_sections(
            sections: &[ChapterSection],
            dir_prefix: &str,
            slug_prefix: &str,
            page_count: usize,
            seen_keys: &mut HashSet<String>,
            out: &mut Vec<FlatChapterNode>,
        ) {
            for sec in sections {
                let Ok(base_slug) = slugify(&sec.title) else {
                    continue;
                };
                let mut slug = base_slug.clone();
                let mut suffix = 2usize;
                loop {
                    let key = if slug_prefix.is_empty() {
                        slug.clone()
                    } else {
                        format!("{slug_prefix}/{slug}")
                    };
                    if seen_keys.insert(key.clone()) {
                        let rel_path = format!("{dir_prefix}/{slug}.md");
                        let child_dir = format!("{dir_prefix}/{slug}");
                        out.push(FlatChapterNode {
                            slug_key: key.clone(),
                            rel_path,
                            title: sec.title.clone(),
                            page: sec.page.clamp(1, page_count),
                        });
                        if !sec.children.is_empty() {
                            flatten_sections(
                                &sec.children,
                                &child_dir,
                                &key,
                                page_count,
                                seen_keys,
                                out,
                            );
                        }
                        break;
                    }
                    slug = format!("{base_slug}-{suffix}");
                    suffix += 1;
                }
            }
        }

        let mut seen_keys = HashSet::new();
        let mut flat_nodes = Vec::new();
        flatten_sections(
            &sections,
            crate::config::CHAPTERS_DIR_NAME,
            "",
            page_count,
            &mut seen_keys,
            &mut flat_nodes,
        );

        let annotations = self.repo.load_annotations(project_slug, dom_slug).ok();
        let mut assigned: Vec<Vec<&Underline>> = vec![Vec::new(); flat_nodes.len()];
        if let Some(ann) = annotations.as_ref() {
            for ul in &ann.underlines {
                let target = flat_nodes
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, node)| node.page <= ul.page)
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                if let Some(bucket) = assigned.get_mut(target) {
                    bucket.push(ul);
                }
            }
        }

        let mut created_count = 0usize;
        for (idx, node) in flat_nodes.iter().enumerate() {
            if !existing_slugs.insert(node.slug_key.clone()) {
                continue;
            }
            if self
                .repo
                .create_structured_chapter_at_rel(
                    project_slug,
                    dom_slug,
                    &node.rel_path,
                    &node.title,
                    node.page,
                    &assigned[idx],
                )
                .is_ok()
            {
                created_count += 1;
            }
        }

        if created_count > 0 || !sections.is_empty() {
            // Reorder `dom.chapters` into recursive parent->child pre-order so sub-levels
            // always sit directly beneath their parent chapter (even when added on re-parse).
            if let Ok(mut refreshed) = self.repo.load_dom(project_slug, dom_slug) {
                let mut outline_order: Vec<String> = Vec::with_capacity(refreshed.chapters.len());
                let mut used = HashSet::new();
                for node in &flat_nodes {
                    if let Some(found) = refreshed.chapters.iter().find(|rel| {
                        chapter_rel_slug(rel).as_deref() == Some(node.slug_key.as_str())
                    }) && used.insert(found.clone())
                    {
                        outline_order.push(found.clone());
                    }
                }
                for rel in &refreshed.chapters {
                    if used.insert(rel.clone()) {
                        outline_order.push(rel.clone());
                    }
                }
                let ordered: Vec<String> = order_chapters_preorder(&outline_order)
                    .into_iter()
                    .map(|(rel, _, _)| rel)
                    .collect();
                if refreshed.chapters != ordered {
                    refreshed.chapters = ordered;
                    let _ = self.repo.update_dom(project_slug, dom_slug, refreshed);
                }
            }
        }

        created_count
    }

    pub fn auto_parse_pdf_chapters(&self, project_slug: &str, dom_slug: &str) -> usize {
        let created_count = self.ensure_dom_chapters(project_slug, dom_slug);
        // Always sync embedded PDF annotations (`/Underline` and `/Highlight`) and repair
        // any stale `chapter` references, even when all chapter `.md` files already exist.
        let _ = self.import_embedded_pdf_annotations(project_slug, dom_slug);
        created_count
    }

    /// Detects and imports embedded PDF annotations (`/Underline`, `/Highlight`, `/Squiggly`,
    /// and heuristic horizontal `/Line` / `/Ink` strokes) into `annotations.json` and their
    /// owning chapter `.md` files (idempotent across re-opens). Also repairs stale `chapter`
    /// fields on existing underlines using `find_chapter_for_page`.
    pub fn import_embedded_pdf_annotations(&self, project_slug: &str, dom_slug: &str) -> usize {
        self.import_embedded_pdf_annotations_report(project_slug, dom_slug)
            .0
    }

    /// Same as `import_embedded_pdf_annotations`, also returning scan diagnostics/warnings.
    pub fn import_embedded_pdf_annotations_report(
        &self,
        project_slug: &str,
        dom_slug: &str,
    ) -> (usize, crate::pdf::AnnotationScanReport) {
        let mut empty_report = crate::pdf::AnnotationScanReport::default();
        let Ok(dom) = self.repo.load_dom(project_slug, dom_slug) else {
            return (0, empty_report);
        };
        let pdf_path = self.repo.dom_pdf_path(project_slug, &dom);
        let cache_dir = self.repo.dom_cache_dir(project_slug, dom_slug);
        let Ok(mut annotations) = self.repo.load_annotations(project_slug, dom_slug) else {
            return (0, empty_report);
        };

        // Strip legacy `> — [p.<n>](copinote://ul/<id>)` lines from existing chapter `.md` files.
        for rel in &dom.chapters {
            if let Ok(md) = self.repo.load_chapter(project_slug, dom_slug, rel) {
                let (cleaned, removed) = strip_legacy_underline_link_lines(&md);
                if removed > 0 {
                    let _ = self.repo.save_chapter(project_slug, dom_slug, rel, &cleaned);
                }
            }
        }

        let mut dirty = false;
        let mut chapters_by_page = Vec::new();
        for ul in &annotations.underlines {
            let owner = self.find_chapter_for_page(project_slug, dom_slug, ul.page);
            chapters_by_page.push(owner);
        }
        for (ul, owner) in annotations.underlines.iter_mut().zip(chapters_by_page) {
            if owner.is_some() && ul.chapter != owner {
                ul.chapter = owner;
                dirty = true;
            }
        }

        let report = match self.pdf_backend.extract_annotations_report(&pdf_path) {
            Ok(r) => r,
            Err(err) => {
                empty_report.warning = Some(err.to_string());
                empty_report
            }
        };
        let mut imported = 0usize;

        for ann in &report.annotations {
            let quote = if !ann.quote.trim().is_empty() {
                ann.quote.trim().to_owned()
            } else if let Ok(Some(page_bboxes)) = get_or_extract_page_bboxes(
                self.pdf_backend.as_ref(),
                &pdf_path,
                &cache_dir,
                ann.page,
            ) {
                extract_text_for_rects(&page_bboxes, &ann.rects, &ann.subtype)
            } else {
                String::new()
            };

            let norm_quote = normalize_quote(&quote);
            if let Some(existing) = annotations.underlines.iter().find(|u| {
                u.page == ann.page
                    && ((!norm_quote.is_empty() && normalize_quote(&u.quote) == norm_quote)
                        || rects_nearly_equal(&u.rects, &ann.rects))
            }) {
                if let Some(rel) = existing.chapter.as_deref() {
                    let _ = self.append_underline_to_chapter_if_missing(
                        project_slug,
                        dom_slug,
                        rel,
                        existing,
                    );
                }
                continue;
            }

            let owner = self.find_chapter_for_page(project_slug, dom_slug, ann.page);
            let final_quote = if quote.is_empty() {
                format!("({} on p.{})", ann.subtype, ann.page)
            } else {
                quote
            };
            let Ok(ul) = Underline::new(
                ann.page,
                ann.rects.clone(),
                final_quote,
                ann.color.clone(),
                owner.clone(),
            ) else {
                continue;
            };
            if let Some(rel) = owner.as_deref() {
                let _ = self.append_underline_to_chapter_if_missing(
                    project_slug,
                    dom_slug,
                    rel,
                    &ul,
                );
            }
            annotations.add(ul);
            dirty = true;
            imported += 1;
        }

        if dirty {
            let _ = self.repo.save_annotations(project_slug, dom_slug, &annotations);
        }
        (imported, report)
    }

    fn resolve_refresh_target(&self) -> Option<(String, String)> {
        if self.focus == Focus::LiveNote && self.is_editing_in_focus_mode() {
            if let Some(RightEditor::Chapter(ch)) = self.active_editor.as_ref()
                && !ch.dom_slug.is_empty()
            {
                return Some((ch.project_slug.clone(), ch.dom_slug.clone()));
            }
        }
        if self.focus == Focus::RightPanel {
            if let RightPanelView::OpenDom {
                project_slug,
                dom_slug,
            } = &self.right_panel
            {
                return Some((project_slug.clone(), dom_slug.clone()));
            }
            if matches!(self.right_panel, RightPanelView::Edit) {
                match self.active_editor.as_ref() {
                    Some(RightEditor::Chapter(ch)) | Some(RightEditor::Note(ch)) => {
                        return Some((ch.project_slug.clone(), ch.dom_slug.clone()));
                    }
                    Some(RightEditor::Dom(dom)) => {
                        return Some((dom.project_slug.clone(), dom.original_slug.clone()));
                    }
                    _ => {}
                }
            }
        }
        if let Some(ctx) = self.selected_dom_context() {
            return Some(ctx);
        }
        self.pdf_viewer
            .as_ref()
            .map(|v| (v.project_slug.clone(), v.dom_slug.clone()))
    }

    /// `/refresh`: syncs updated bytes from `dom.source_path` (if changed externally),
    /// clears stale rendered page PNGs, re-scans embedded/external annotations,
    /// reloads a clean open `ChapterEditor` if affected, and refreshes the viewer.
    pub fn refresh_active_pdf_annotations(&mut self) {
        let Some((project_slug, dom_slug)) = self.resolve_refresh_target() else {
            self.set_status(
                StatusLevel::Error,
                "Select or open a PDF before running /refresh",
            );
            return;
        };

        let (source_found, pdf_updated) =
            match self.repo.sync_dom_pdf_from_source(&project_slug, &dom_slug) {
                Ok(res) => res,
                Err(err) => {
                    self.set_status(StatusLevel::Error, format!("Refresh failed: {err}"));
                    return;
                }
            };

        let cache_dir = self.repo.dom_cache_dir(&project_slug, &dom_slug);
        if pdf_updated {
            clear_rendered_page_pngs(&cache_dir);
        }

        let is_open = self
            .pdf_viewer
            .as_ref()
            .is_some_and(|v| v.project_slug == project_slug && v.dom_slug == dom_slug);
        if is_open && pdf_updated
            && let Some(viewer) = self.pdf_viewer.as_mut()
        {
            viewer.current_bboxes = None;
            viewer.search_index = None;
            viewer.invalidate_protocol_cache();
        }

        let chapters_empty = self
            .repo
            .load_dom(&project_slug, &dom_slug)
            .map(|d| d.chapters.is_empty())
            .unwrap_or(false);
        let created_chapters = if pdf_updated || chapters_empty {
            self.ensure_dom_chapters(&project_slug, &dom_slug)
        } else {
            0
        };
        if created_chapters > 0 {
            let _ = self.reload_tree();
        }

        let (imported, scan_report) =
            self.import_embedded_pdf_annotations_report(&project_slug, &dom_slug);

        if is_open && (pdf_updated || imported > 0) {
            if let Some(viewer) = self.pdf_viewer.as_mut() {
                viewer.invalidate_protocol_cache();
            }
            self.reload_pdf_page_image();
        }

        let mut skipped_dirty_editor = false;
        if imported > 0
            && let Some(RightEditor::Chapter(ch_ed)) = self.active_editor.as_ref()
            && ch_ed.project_slug == project_slug
            && ch_ed.dom_slug == dom_slug
        {
            if ch_ed.dirty {
                skipped_dirty_editor = true;
            } else if let Ok(content) =
                self.repo
                    .load_chapter(&ch_ed.project_slug, &ch_ed.dom_slug, &ch_ed.rel_path)
            {
                let mut reloaded = ChapterEditor::new(
                    ch_ed.project_slug.clone(),
                    ch_ed.dom_slug.clone(),
                    ch_ed.rel_path.clone(),
                    &content,
                );
                reloaded.row = ch_ed.row.min(reloaded.lines.len().saturating_sub(1));
                self.active_editor = Some(RightEditor::Chapter(reloaded));
            }
        }

        self.refresh_preview();
        if pdf_updated || imported > 0 || created_chapters > 0 {
            self.trigger_auto_sync();
        }

        let diag_suffix = if imported == 0 {
            if let Some(warn) = &scan_report.warning {
                format!(" ({warn})")
            } else if !scan_report.unhandled_subtypes.is_empty() {
                let seen: Vec<String> = scan_report
                    .unhandled_subtypes
                    .iter()
                    .map(|(k, v)| format!("{v} {k}"))
                    .collect();
                format!(" (seen: {})", seen.join(", "))
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let msg = if !source_found {
            if imported > 0 {
                format!("Source file missing — scanned managed copy ({imported} new annotation(s))")
            } else {
                format!("Source file missing — scanned managed copy (no new annotations){diag_suffix}")
            }
        } else if pdf_updated && imported > 0 {
            format!("Refreshed PDF & imported {imported} new annotation(s)")
        } else if imported > 0 {
            format!("Imported {imported} new annotation(s)")
        } else if pdf_updated {
            format!("Refreshed PDF (no new annotations found){diag_suffix}")
        } else {
            format!("No new external annotations found{diag_suffix}")
        };
        let level = if imported == 0 && scan_report.warning.is_some() {
            StatusLevel::Error
        } else {
            StatusLevel::Info
        };
        if skipped_dirty_editor {
            self.set_status(level, format!("{msg} (unsaved chapter buffer kept)"));
        } else {
            self.set_status(level, msg);
        }
    }

    pub fn open_pdf_path(&mut self, raw_path: &str) {
        if let Some((project_slug, dom_slug, _)) = self.import_pdf_to_dom(raw_path) {
            self.open_dom_pdf(&project_slug, &dom_slug);
        }
    }

    /// Loads an existing DOM's managed PDF into the right-panel read-only viewer.
    pub fn open_dom_pdf(&mut self, project_slug: &str, dom_slug: &str) {
        let dom = match self.repo.load_dom(project_slug, dom_slug) {
            Ok(d) => d,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };

        let pdf_path = self.repo.dom_pdf_path(project_slug, &dom);
        let cache_dir = self.repo.dom_cache_dir(project_slug, &dom.slug);
        // Auto-parse PDF into structured chapter Markdown files on `/open` as well.
        let _created_chapters = self.auto_parse_pdf_chapters(project_slug, &dom.slug);

        let sha_mismatch = storage_fs::sha256_file(&pdf_path)
            .map(|h| h != dom.pdf_sha256)
            .unwrap_or(false);

        let page_count = if dom.page_count > 0 {
            dom.page_count
        } else {
            self.pdf_backend.page_count(&pdf_path).unwrap_or(1).max(1)
        };

        // Load only page 1's bboxes on Halfblocks for B+guard text fallback; in Sixel/Kitty
        // image mode, defer loading completely until Text view (`t`) or Annotate (`/edit`).
        let current_bboxes = if self.picker.protocol_type() == ProtocolType::Halfblocks {
            get_or_extract_page_bboxes(self.pdf_backend.as_ref(), &pdf_path, &cache_dir, 1)
                .ok()
                .flatten()
        } else {
            None
        };

        // Auto-switch to crisp Text view when stuck on Halfblocks, unless page 1 is scanned.
        let initial_display = if self.picker.protocol_type() == ProtocolType::Halfblocks
            && current_bboxes.as_ref().is_some_and(|p| !p.is_scanned())
        {
            PdfDisplayMode::Text
        } else {
            PdfDisplayMode::Image
        };

        self.pdf_viewer = Some(PdfViewerState {
            project_slug: project_slug.to_owned(),
            dom_slug: dom.slug.clone(),
            dom_title: dom.title.clone(),
            pdf_path,
            cache_dir,
            page_count,
            current_page: 1,
            dpi: DEFAULT_RENDER_DPI,
            display_mode: initial_display,
            zoom_pct: 100,
            scroll_px: 0,
            max_scroll_px: 0,
            text_scroll: 0,
            max_text_scroll: 0,
            current_bboxes,
            composited_image: None,
            last_slice_key: None,
            last_viewport: None,
            annotations_rev: 0,
            protocol: None,
            protocol_key: None,
            protocol_cache: VecDeque::new(),
            loading_page: false,
            page_underline_count: 0,
            annotate: PdfAnnotateState::default(),
            pending_annotations: None,
            dirty: false,
            last_error: None,
            search_index: None,
        });

        self.reload_pdf_page_image();
        self.expand_dom(project_slug, &dom.slug);
        let _ = self.reload_tree();
        self.select_pdf(project_slug, &dom.slug);
        self.right_panel = RightPanelView::OpenDom {
            project_slug: project_slug.to_owned(),
            dom_slug: dom.slug.clone(),
        };
        self.show_floating_browser = false;
        self.floating_cursor = 0;
        self.floating_query.clear();
        self.left_panel = LeftPanelView::Browser;
        self.live_note = None;
        self.trigger_auto_sync();
        self.focus_right_panel();

        if sha_mismatch {
            self.set_status(
                StatusLevel::Error,
                format!(
                    "Warning: '{}' SHA-256 changed externally (opened page 1/{page_count})",
                    dom.title
                ),
            );
        } else {
            self.status = None;
        }
    }

    /// Decodes the current page PNG and composites underlines (+ annotate highlight if active).
    fn load_current_composited_image(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return;
        };

        let png_path = match get_or_render_page(
            self.pdf_backend.as_ref(),
            &viewer.pdf_path,
            &viewer.cache_dir,
            viewer.current_page,
            viewer.dpi,
        ) {
            Ok(path) => path,
            Err(err) => {
                viewer.last_error = Some(err.to_string());
                viewer.composited_image = None;
                viewer.protocol = None;
                viewer.protocol_key = None;
                return;
            }
        };

        let base = match image::open(&png_path) {
            Ok(img) => img,
            Err(first_err) => {
                // Self-heal a corrupted/truncated cached PNG (e.g., from an earlier crash or race).
                let _ = std::fs::remove_file(&png_path);
                let retry_result = get_or_render_page(
                    self.pdf_backend.as_ref(),
                    &viewer.pdf_path,
                    &viewer.cache_dir,
                    viewer.current_page,
                    viewer.dpi,
                )
                .map_err(|e| e.to_string())
                .and_then(|retry_path| {
                    image::open(&retry_path)
                        .map_err(|e| format!("Failed to decode {}: {e}", retry_path.display()))
                });
                match retry_result {
                    Ok(img) => img,
                    Err(_) => {
                        viewer.last_error = Some(format!(
                            "Failed to decode {}: {first_err}",
                            png_path.display()
                        ));
                        viewer.composited_image = None;
                        viewer.protocol = None;
                        viewer.protocol_key = None;
                        return;
                    }
                }
            }
        };

        let annotations = viewer
            .pending_annotations
            .clone()
            .or_else(|| {
                self.repo
                    .load_annotations(&viewer.project_slug, &viewer.dom_slug)
                    .ok()
            });
        let page_underlines = annotations
            .as_ref()
            .map(|a| a.for_page(viewer.current_page))
            .unwrap_or_default();
        viewer.page_underline_count = page_underlines.len();

        let active_id = viewer.annotate.active_underline_id.as_deref();
        let mut composited = apply_underlines_into(base, &page_underlines, active_id);

        if viewer.annotate.active
            && let Some(page_bboxes) = viewer.current_bboxes.as_ref()
            && page_bboxes.page == viewer.current_page
        {
            let (sel_rects, _) = viewer.annotate.selection_rects_and_quote(page_bboxes);
            if !sel_rects.is_empty() {
                let mut rgba = composited.into_rgba8();
                for rect in sel_rects {
                    draw_highlight_rect(&mut rgba, rect, Rgba([0, 190, 255, 80]));
                }
                // Only scroll minimally if the active cursor line is outside the visible viewport,
                // rather than re-centering on the full selection midpoint (which jumps to the top).
                if viewer.max_scroll_px > 0
                    && let Some(cur_line) = page_bboxes.lines.get(viewer.annotate.line_idx)
                {
                    let img_h = rgba.height() as f64;
                    let vp_h = rgba.height().saturating_sub(viewer.max_scroll_px) as f64;
                    let cur_y0 = cur_line.rect.y0 * img_h;
                    let cur_y1 = cur_line.rect.y1 * img_h;
                    let scroll = viewer.scroll_px.min(viewer.max_scroll_px) as f64;
                    if cur_y0 < scroll {
                        viewer.scroll_px =
                            cur_y0.floor().clamp(0.0, viewer.max_scroll_px as f64) as u32;
                    } else if cur_y1 > scroll + vp_h {
                        viewer.scroll_px = (cur_y1 - vp_h)
                            .ceil()
                            .clamp(0.0, viewer.max_scroll_px as f64)
                            as u32;
                    }
                }
                composited = DynamicImage::ImageRgba8(rgba);
            }
        }

        viewer.composited_image = Some(composited);
        viewer.last_error = None;
    }

    pub fn reload_pdf_page_image(&mut self) {
        self.load_current_composited_image();
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.last_slice_key = None;
            viewer.loading_page = false;
        }
        self.prefetch_adjacent_pages();
    }

    /// Drains finished background pre-encoded pages into the bounded LRU cache.
    /// Returns `true` if the currently visible page was updated (caller should redraw).
    pub fn poll_prefetch_results(&mut self) -> bool {
        let Some(worker) = self.prefetch_worker.as_ref() else {
            return false;
        };
        let mut results = Vec::new();
        while let Ok(res) = worker.rx.try_recv() {
            results.push(res);
        }
        if results.is_empty() {
            return false;
        }
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return false;
        };
        for res in results {
            if res.key.project_slug != viewer.project_slug
                || res.key.dom_slug != viewer.dom_slug
                || res.key.annotations_rev != viewer.annotations_rev
            {
                continue;
            }
            viewer.cache_insert(res.key, res.underline_count, res.image);
        }
        false
    }

    /// Queues adjacent pages (`current_page + 1`, `current_page - 1`) on the single
    /// persistent background worker for PNG rendering + fast encoding.
    fn prefetch_adjacent_pages(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return;
        };
        if viewer.display_mode != PdfDisplayMode::Image {
            return;
        }
        let mut pages = Vec::new();
        if viewer.current_page < viewer.page_count {
            pages.push(viewer.current_page + 1);
        }
        if viewer.current_page > 1 {
            pages.push(viewer.current_page - 1);
        }
        if pages.is_empty() {
            return;
        }
        let Some((area_w, area_h)) = viewer.last_viewport else {
            return;
        };

        let annotations = viewer
            .pending_annotations
            .clone()
            .or_else(|| {
                self.repo
                    .load_annotations(&viewer.project_slug, &viewer.dom_slug)
                    .ok()
            });
        let project_slug = viewer.project_slug.clone();
        let dom_slug = viewer.dom_slug.clone();
        let pdf_path = viewer.pdf_path.clone();
        let cache_dir = viewer.cache_dir.clone();
        let dpi = viewer.dpi;
        let annotations_rev = viewer.annotations_rev;
        let area = Rect::new(0, 0, area_w, area_h);
        let is_tmux = self.is_tmux;

        let jobs: Vec<PrefetchJob> = pages
            .into_iter()
            .filter_map(|page| {
                let key = PdfCacheKey {
                    project_slug: project_slug.clone(),
                    dom_slug: dom_slug.clone(),
                    page,
                    dpi,
                    area_w,
                    area_h,
                    annotations_rev,
                };
                if viewer.has_cached_protocol(&key) {
                    return None;
                }
                let underlines = annotations
                    .as_ref()
                    .map(|a| a.for_page(page).into_iter().cloned().collect())
                    .unwrap_or_default();
                Some(PrefetchJob {
                    key,
                    pdf_path: pdf_path.clone(),
                    cache_dir: cache_dir.clone(),
                    underlines,
                    picker: self.picker,
                    area,
                    is_tmux,
                    backend: Arc::clone(&self.pdf_backend),
                })
            })
            .collect();

        if jobs.is_empty() {
            return;
        }
        let worker = self.prefetch_worker.get_or_insert_with(PdfPrefetchWorker::spawn);
        for job in jobs {
            worker.enqueue_prefetch(job);
        }
    }

    /// Lazily loads only the active page's bounding boxes (~32 KB avg) into RAM.
    pub fn ensure_current_page_bboxes(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return;
        };
        if viewer
            .current_bboxes
            .as_ref()
            .is_some_and(|b| b.page == viewer.current_page)
        {
            return;
        }
        viewer.current_bboxes = get_or_extract_page_bboxes(
            self.pdf_backend.as_ref(),
            &viewer.pdf_path,
            &viewer.cache_dir,
            viewer.current_page,
        )
        .ok()
        .flatten();
    }

    pub fn pdf_goto_page(&mut self, page: usize) {
        self.pdf_goto_page_with_pos(page, false);
    }

    /// Navigates to `page`, landing at the bottom (`at_end = true`) or top (`at_end = false`).
    pub fn pdf_goto_page_with_pos(&mut self, page: usize, at_end: bool) {
        // Before leaving the active chapter/section's page range, snapshot its last in-range
        // save point so scrolling past a boundary never loses progress or crosses into another part.
        if let Some((p, d, rel, cur_page, page_count)) = self
            .pdf_viewer
            .as_ref()
            .and_then(|v| {
                self.last_opened_chapter
                    .as_ref()
                    .filter(|(lp, ld, _)| lp == &v.project_slug && ld == &v.dom_slug)
                    .map(|(lp, ld, r)| {
                        (
                            lp.clone(),
                            ld.clone(),
                            r.clone(),
                            v.current_page,
                            v.page_count.max(1),
                        )
                    })
            })
        {
            let clamped = page.clamp(1, page_count);
            if clamped != cur_page
                && let Some((start, end)) = self.chapter_page_range(&p, &d, &rel)
                && cur_page >= start
                && cur_page <= end
                && (clamped < start || clamped > end)
            {
                self.record_current_chapter_save_point();
            }
        }

        let (changed, needs_bboxes) = {
            let Some(viewer) = self.pdf_viewer.as_mut() else {
                return;
            };
            let clamped = page.clamp(1, viewer.page_count.max(1));
            if clamped != viewer.current_page {
                viewer.current_page = clamped;
                if at_end {
                    viewer.scroll_px = u32::MAX;
                    viewer.text_scroll = usize::MAX;
                } else {
                    viewer.scroll_px = 0;
                    viewer.text_scroll = 0;
                }
                viewer.current_bboxes = None;
                viewer.annotate.reset_cursor();
                (
                    true,
                    viewer.display_mode == PdfDisplayMode::Text || viewer.annotate.active,
                )
            } else {
                (false, false)
            }
        };
        if changed {
            if needs_bboxes {
                self.ensure_current_page_bboxes();
                if at_end
                    && let Some(viewer) = self.pdf_viewer.as_mut()
                    && viewer.annotate.active
                    && let Some(page_bboxes) = viewer.current_bboxes.as_ref()
                    && !page_bboxes.lines.is_empty()
                {
                    viewer.annotate.line_idx = page_bboxes.lines.len() - 1;
                    viewer.annotate.word_idx = page_bboxes.lines[viewer.annotate.line_idx]
                        .words
                        .len()
                        .saturating_sub(1);
                }
            }
            self.reload_pdf_page_image();
        }
    }

    pub fn toggle_pdf_display_mode(&mut self) {
        let switched_to_text = {
            let Some(viewer) = self.pdf_viewer.as_mut() else {
                return;
            };
            viewer.display_mode = match viewer.display_mode {
                PdfDisplayMode::Image => PdfDisplayMode::Text,
                PdfDisplayMode::Text => PdfDisplayMode::Image,
            };
            viewer.last_slice_key = None;
            if viewer.display_mode == PdfDisplayMode::Image && !viewer.annotate.active {
                viewer.current_bboxes = None;
            }
            viewer.display_mode == PdfDisplayMode::Text
        };
        if switched_to_text {
            self.ensure_current_page_bboxes();
        }
        let label = if switched_to_text { "Text" } else { "Image" };
        self.set_status(StatusLevel::Info, format!("PDF display: {label}"));
    }

    pub fn adjust_pdf_zoom(&mut self, delta: i16) {
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return;
        };
        let next = (viewer.zoom_pct as i16 + delta)
            .clamp(PDF_ZOOM_MIN_PCT as i16, PDF_ZOOM_MAX_PCT as i16) as u16;
        if next != viewer.zoom_pct {
            viewer.zoom_pct = next;
            viewer.last_slice_key = None;
            self.set_status(StatusLevel::Info, format!("PDF zoom: {next}%"));
        }
    }

    pub fn select_pdf(&mut self, project_slug: &str, dom_slug: &str) {
        if let Some(idx) = self.nodes.iter().position(|n| {
            matches!(
                &n.entity,
                EntityRef::Pdf {
                    project_slug: p,
                    dom_slug: d,
                    ..
                } if p == project_slug && d == dom_slug
            )
        }) {
            self.cursor = idx;
            self.refresh_preview();
        }
    }

    pub fn set_status(&mut self, level: StatusLevel, text: impl Into<String>) {
        self.status = Some(StatusMessage {
            level,
            text: text.into(),
        });
    }

    pub fn has_right_panel(&self) -> bool {
        !matches!(self.right_panel, RightPanelView::Hidden)
    }

    pub fn close_right_panel(&mut self) {
        if self.is_dirty() {
            if self.is_focus_mode() {
                self.focus = Focus::RightPanel;
            } else {
                self.focus = Focus::Browser;
            }
            self.set_status(
                StatusLevel::Error,
                "Unsaved changes in editor — save (:w) or discard (:q!) before closing",
            );
            return;
        }
        self.force_close_right_panel();
    }

    pub fn force_close_right_panel(&mut self) {
        let was_focus_mode = self.is_focus_mode();
        let exited = self.active_editor.take();
        let exited_note_or_chapter = matches!(
            exited,
            Some(RightEditor::Chapter(_) | RightEditor::Note(_))
        );
        let exited_chapter = match exited {
            Some(RightEditor::Chapter(ch)) => Some((ch.project_slug, ch.dom_slug, ch.rel_path)),
            _ => None,
        };

        // Only return to read-only Live Note / Focus Mode when exiting an editor that was
        // launched *inside* Focus Mode. Editing from the Browser always returns to Browser.
        if was_focus_mode && exited_note_or_chapter {
            if let Some((p, d, rel)) = self.last_opened_chapter.clone() {
                let same_pdf_loaded = self
                    .pdf_viewer
                    .as_ref()
                    .is_some_and(|v| v.project_slug == p && v.dom_slug == d);
                if same_pdf_loaded {
                    if let Some(viewer) = self.pdf_viewer.as_mut() {
                        viewer.annotate.active = false;
                        viewer.pending_annotations = None;
                        viewer.dirty = false;
                        viewer.invalidate_protocol_cache();
                        if viewer.display_mode == PdfDisplayMode::Image {
                            viewer.current_bboxes = None;
                        }
                    }
                    self.right_panel = RightPanelView::OpenDom {
                        project_slug: p.clone(),
                        dom_slug: d.clone(),
                    };
                    if let Ok(content) = self.repo.load_chapter(&p, &d, &rel) {
                        self.live_note = Some(ChapterEditor::new(p, d, rel, &content));
                    } else {
                        self.sync_live_note();
                    }
                    self.focus = Focus::LiveNote;
                    return;
                }
                let display = rel
                    .rsplit('/')
                    .next()
                    .unwrap_or(rel.as_str())
                    .strip_suffix(".md")
                    .unwrap_or(rel.as_str())
                    .to_owned();
                self.open_chapter_in_pdf(&p, &d, &rel, &display);
                self.focus = Focus::LiveNote;
                return;
            }
            if let Some((p, d, rel)) = exited_chapter {
                let display = rel
                    .rsplit('/')
                    .next()
                    .unwrap_or(rel.as_str())
                    .strip_suffix(".md")
                    .unwrap_or(rel.as_str())
                    .to_owned();
                self.open_chapter_in_pdf(&p, &d, &rel, &display);
                self.focus = Focus::LiveNote;
                return;
            }
        }

        self.record_current_chapter_save_point();
        self.right_panel = RightPanelView::Hidden;
        self.last_focus_search_matches.clear();
        self.last_focus_search_idx = 0;
        self.last_focus_search_query.clear();
        self.show_floating_browser = false;
        self.floating_cursor = 0;
        self.floating_query.clear();
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.annotate.active = false;
            viewer.pending_annotations = None;
            viewer.dirty = false;
            viewer.invalidate_protocol_cache();
            viewer.composited_image = None;
            if viewer.display_mode == PdfDisplayMode::Image {
                viewer.current_bboxes = None;
            }
        }
        if matches!(self.focus, Focus::RightPanel) {
            self.focus = if self.is_note_in_left_panel() {
                Focus::LiveNote
            } else {
                Focus::Browser
            };
        }
        crate::pdf::trim_heap();
    }

    pub fn target_breadcrumb(&self) -> String {
        let Some(entity) = self.selected_entity() else {
            return "No selection".to_owned();
        };
        match entity {
            EntityRef::Project { name, .. } => name,
            EntityRef::Note {
                project_slug,
                display_name,
                ..
            } => {
                let p_name = self
                    .repo
                    .load_project(&project_slug)
                    .map(|p| p.name)
                    .unwrap_or(project_slug);
                format!("{p_name} > {display_name}")
            }
            EntityRef::Dom {
                project_slug,
                title,
                ..
            } => {
                let p_name = self
                    .repo
                    .load_project(&project_slug)
                    .map(|p| p.name)
                    .unwrap_or(project_slug);
                format!("{p_name} > {title}")
            }
            EntityRef::Pdf {
                project_slug,
                filename,
                ..
            } => {
                let p_name = self
                    .repo
                    .load_project(&project_slug)
                    .map(|p| p.name)
                    .unwrap_or(project_slug);
                format!("{p_name} > {filename}")
            }
            EntityRef::Chapter {
                project_slug,
                dom_slug,
                display_name,
                ..
            } => {
                let p_name = self
                    .repo
                    .load_project(&project_slug)
                    .map(|p| p.name)
                    .unwrap_or_else(|_| project_slug.clone());
                let d_title = self
                    .repo
                    .load_dom(&project_slug, &dom_slug)
                    .map(|d| d.title)
                    .unwrap_or(dom_slug);
                format!("{p_name} > {d_title} > {display_name}")
            }
        }
    }

    /// Returns ranked fuzzy matches across all projects, DOMs, PDFs, and chapters
    /// (including nodes inside collapsed parents).
    /// Searches case-insensitively inside all standalone/nested note and DOM chapter `.md` files.
    pub fn global_note_matches(&self) -> Vec<FuzzyMatch> {
        let query = self.fuzzy_input.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let query_lower = query.to_lowercase();
        let mut out = Vec::new();
        let Ok(projects) = self.repo.list_projects() else {
            return out;
        };
        for project in projects {
            if let Ok(notes) = self.repo.list_notes(&project.slug) {
                for note in notes {
                    let Ok(content) = self.repo.load_note(&project.slug, &note.rel_path) else {
                        continue;
                    };
                    let display_name = note
                        .rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(note.rel_path.as_str())
                        .strip_suffix(".md")
                        .unwrap_or(note.rel_path.as_str())
                        .to_owned();
                    let crumb = format!("{} > {}", project.name, note.rel_path);
                    for (line_idx, line) in content.lines().enumerate() {
                        if line.to_lowercase().contains(&query_lower) {
                            let snippet = line.trim().to_owned();
                            let score = if display_name.to_lowercase().contains(&query_lower) {
                                200
                            } else {
                                100
                            };
                            out.push(FuzzyMatch {
                                name: display_name.clone(),
                                breadcrumb: crumb.clone(),
                                entity: EntityRef::Note {
                                    project_slug: project.slug.clone(),
                                    rel_path: note.rel_path.clone(),
                                    display_name: display_name.clone(),
                                },
                                score,
                                matched_line: Some(line_idx),
                                matched_page: None,
                                snippet: Some(snippet),
                            });
                        }
                    }
                }
            }
            let Ok(doms) = self.repo.list_doms(&project.slug) else {
                continue;
            };
            for dom in doms {
                let dom_crumb = format!("{} > {}", project.name, dom.title);
                for rel_path in &dom.chapters {
                    let Ok(content) = self.repo.load_chapter(&project.slug, &dom.slug, rel_path)
                    else {
                        continue;
                    };
                    let display_name = rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(rel_path.as_str())
                        .strip_suffix(".md")
                        .unwrap_or(rel_path.as_str())
                        .to_owned();
                    for (line_idx, line) in content.lines().enumerate() {
                        if line.to_lowercase().contains(&query_lower) {
                            let snippet = line.trim().to_owned();
                            let score = if display_name.to_lowercase().contains(&query_lower) {
                                200
                            } else {
                                100
                            };
                            out.push(FuzzyMatch {
                                name: display_name.clone(),
                                breadcrumb: dom_crumb.clone(),
                                entity: EntityRef::Chapter {
                                    project_slug: project.slug.clone(),
                                    dom_slug: dom.slug.clone(),
                                    rel_path: rel_path.clone(),
                                    display_name: display_name.clone(),
                                },
                                score,
                                matched_line: Some(line_idx),
                                matched_page: None,
                                snippet: Some(snippet),
                            });
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.matched_line.cmp(&b.matched_line))
        });
        out
    }

    /// Computes the inclusive `[start_page, end_page]` bounds for `rel_path` based on YAML
    /// `page:` frontmatter across `dom.chapters` in tree pre-order.
    ///
    /// - Parent chapters span through their descendants up to the page before the next
    ///   non-descendant chapter/section with frontmatter.
    /// - Sections and sub-sections span up to the page before the next non-descendant part
    ///   (same-page siblings yield `start_page..=start_page`).
    /// - Returns `None` when `rel_path` has no explicit `page:` frontmatter.
    pub fn chapter_page_range(
        &self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
    ) -> Option<(usize, usize)> {
        let dom = self.repo.load_dom(project_slug, dom_slug).ok()?;
        let content = self.repo.load_chapter(project_slug, dom_slug, rel_path).ok()?;
        let start_page = crate::domain::parse_chapter_frontmatter_page(&content)?;
        let total_pages = dom.page_count.max(start_page);

        let ordered = order_chapters_preorder(&dom.chapters);
        let Some(pos) = ordered.iter().position(|(r, _, _)| r == rel_path) else {
            return Some((start_page, total_pages));
        };

        let child_prefix = format!(
            "{}/",
            crate::domain::chapter::chapter_child_dir_rel(rel_path)
        );
        for (other, _, _) in &ordered[pos + 1..] {
            if other.starts_with(&child_prefix) {
                continue;
            }
            if let Ok(md) = self.repo.load_chapter(project_slug, dom_slug, other)
                && let Some(next_start) = crate::domain::parse_chapter_frontmatter_page(&md)
            {
                let end_page = next_start.saturating_sub(1).max(start_page);
                return Some((start_page, end_page.min(total_pages)));
            }
        }

        Some((start_page, total_pages))
    }

    /// Persists the active chapter's reading/cursor position into `dom.toml` if changed.
    /// Refuses to write a PDF page outside the chapter/section's own `[start_page, end_page]`.
    pub fn record_current_chapter_save_point(&mut self) {
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return;
        };
        let p = viewer.project_slug.clone();
        let d = viewer.dom_slug.clone();
        let rel = self
            .last_opened_chapter
            .as_ref()
            .filter(|(lp, ld, _)| lp == &p && ld == &d)
            .map(|(_, _, r)| r.clone())
            .or_else(|| {
                self.live_note
                    .as_ref()
                    .filter(|n| n.project_slug == p && n.dom_slug == d)
                    .map(|n| n.rel_path.clone())
            });
        let Some(rel_path) = rel else {
            return;
        };
        let note_row = self
            .active_editor
            .as_ref()
            .and_then(|ed| match ed {
                RightEditor::Chapter(ch)
                    if ch.project_slug == p && ch.dom_slug == d && ch.rel_path == rel_path =>
                {
                    Some(ch.row)
                }
                _ => None,
            })
            .or_else(|| {
                self.live_note
                    .as_ref()
                    .filter(|n| n.project_slug == p && n.dom_slug == d && n.rel_path == rel_path)
                    .map(|n| n.row)
            })
            .unwrap_or(0);
        let cur_page = viewer.current_page.max(1);
        let scroll_px = viewer.scroll_px;
        let text_scroll = viewer.text_scroll;
        let range = self.chapter_page_range(&p, &d, &rel_path);
        let in_range = range.is_none_or(|(start, end)| cur_page >= start && cur_page <= end);

        let Ok(mut dom) = self.repo.load_dom(&p, &d) else {
            return;
        };
        let sp = if in_range {
            ChapterSavePoint {
                page: cur_page,
                scroll_px,
                text_scroll,
                note_row,
            }
        } else if let Some(existing) = dom.save_point(&rel_path).cloned()
            && range.is_none_or(|(start, end)| existing.page >= start && existing.page <= end)
        {
            // Keep the existing in-range PDF position, updating only the note cursor row.
            ChapterSavePoint {
                note_row,
                ..existing
            }
        } else {
            return;
        };
        if dom.set_save_point(&rel_path, sp) {
            let _ = self.repo.update_dom(&p, &d, dom);
        }
    }

    /// Lazily indexes all extracted PDF page lines for PDF global fuzzy search (`ff`).
    pub fn ensure_pdf_search_index(&mut self) {
        let (pdf_path, cache_dir, needs_index) = match self.pdf_viewer.as_ref() {
            Some(v) => (v.pdf_path.clone(), v.cache_dir.clone(), v.search_index.is_none()),
            None => return,
        };
        if !needs_index {
            return;
        }
        let pages = get_or_extract_all_page_bboxes(
            self.pdf_backend.as_ref(),
            &pdf_path,
            &cache_dir,
        )
        .unwrap_or_default();
        let index: Vec<(usize, Vec<String>)> = pages
            .into_iter()
            .map(|p| {
                let lines = p
                    .lines
                    .into_iter()
                    .map(|l| {
                        l.words
                            .into_iter()
                            .map(|w| w.text)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .filter(|s| !s.trim().is_empty())
                    .collect();
                (p.page, lines)
            })
            .collect();
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.search_index = Some(index);
        }
    }

    /// Opens a standalone note in the left panel (rendered Markdown view).
    pub fn open_note_in_left_panel(&mut self, project_slug: &str, rel_path: &str) {
        match self.repo.load_note(project_slug, rel_path) {
            Ok(content) => {
                self.live_note = Some(ChapterEditor::new(
                    project_slug.to_owned(),
                    String::new(),
                    rel_path.to_owned(),
                    &content,
                ));
                self.left_panel = LeftPanelView::Note;
                self.show_floating_browser = false;
                self.focus = Focus::LiveNote;
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    /// Opens a chapter note in the left panel (rendered Markdown) without changing the right panel.
    pub fn open_chapter_in_left_panel(
        &mut self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
    ) {
        match self.repo.load_chapter(project_slug, dom_slug, rel_path) {
            Ok(content) => {
                self.live_note = Some(ChapterEditor::new(
                    project_slug.to_owned(),
                    dom_slug.to_owned(),
                    rel_path.to_owned(),
                    &content,
                ));
                self.left_panel = LeftPanelView::Note;
                self.show_floating_browser = false;
                self.focus = Focus::LiveNote;
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    /// Opens a chapter note in the left panel (rendered Markdown) and opens its PDF in the right
    /// panel at the linked page.
    pub fn open_chapter_details(
        &mut self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
        display_name: &str,
    ) {
        self.open_chapter_in_pdf(project_slug, dom_slug, rel_path, display_name);
        self.left_panel = LeftPanelView::Note;
        self.show_floating_browser = false;
        self.focus = Focus::LiveNote;
    }

    /// Closes the left-panel rendered note view back to the Browser tree (leaving any open PDF
    /// in the right panel intact).
    pub fn close_left_note_panel(&mut self) {
        self.record_current_chapter_save_point();
        self.left_panel = LeftPanelView::Browser;
        self.show_floating_browser = false;
        self.floating_cursor = 0;
        self.floating_query.clear();
        self.focus = Focus::Browser;
    }

    /// Opens the unified context-adapted fuzzy finder triggered by `ff`:
    /// - `Browser`: fuzzy-finds entities in the browser.
    /// - `LiveNote`: finds notes under the same open PDF (switching only the left note).
    /// - `RightPanel` (PDF open): global search across the opened PDF's notes and pages
    ///   (matches iterated with `n`/`N`).
    pub fn open_fuzzy_finder(&mut self) {
        match self.focus {
            Focus::RightPanel if self.has_open_pdf() => self.open_focus_content_search(),
            Focus::LiveNote
                if self
                    .live_note
                    .as_ref()
                    .is_some_and(|l| !l.dom_slug.is_empty()) =>
            {
                self.open_floating_browser();
            }
            _ => {
                self.fuzzy_input.clear();
                self.fuzzy_cursor = 0;
                self.fuzzy_selected = 0;
                self.global_search_only = false;
                self.focus_content_search = false;
                self.mode = Mode::FuzzySearch;
            }
        }
    }

    /// Opens global fuzzy content search across the entire opened PDF
    /// (all its chapter notes and all extracted PDF page text).
    pub fn open_focus_content_search(&mut self) {
        if !self.has_open_pdf() {
            return;
        }
        self.search_return_focus = if self.focus == Focus::LiveNote {
            Focus::LiveNote
        } else {
            Focus::RightPanel
        };
        self.show_floating_browser = false;
        self.pending_g = false;
        self.pending_f = false;
        self.pending_d = false;
        self.count_buffer.clear();
        self.ensure_pdf_search_index();
        self.fuzzy_input.clear();
        self.fuzzy_cursor = 0;
        self.fuzzy_selected = 0;
        self.global_search_only = false;
        self.focus_content_search = true;
        self.mode = Mode::FuzzySearch;
    }

    /// Fuzzy-searches the entire opened PDF: all of its chapter notes and all PDF page lines.
    pub fn focus_pdf_content_matches(&self) -> Vec<FuzzyMatch> {
        let query = self.fuzzy_input.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return Vec::new();
        };
        let q_chars: Vec<char> = query.to_lowercase().chars().collect();
        let q_lower = query.to_lowercase();
        let score_line = |text: &str| -> Option<usize> {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            if trimmed.to_lowercase().contains(&q_lower) {
                return Some(2000 + subseq_score(&q_chars, trimmed).unwrap_or(0));
            }
            subseq_score(&q_chars, trimmed)
        };

        let mut out = Vec::new();
        let project_slug = &viewer.project_slug;
        let dom_slug = &viewer.dom_slug;
        let dom_title = &viewer.dom_title;

        // 1. Search all chapter notes belonging to the opened PDF.
        if let Ok(dom) = self.repo.load_dom(project_slug, dom_slug) {
            for rel_path in &dom.chapters {
                let Ok(content) = self.repo.load_chapter(project_slug, dom_slug, rel_path) else {
                    continue;
                };
                let display_name = rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(rel_path.as_str())
                    .strip_suffix(".md")
                    .unwrap_or(rel_path.as_str())
                    .to_owned();
                for (line_idx, line) in content.lines().enumerate() {
                    if let Some(score) = score_line(line) {
                        out.push(FuzzyMatch {
                            name: display_name.clone(),
                            breadcrumb: dom_title.clone(),
                            entity: EntityRef::Chapter {
                                project_slug: project_slug.clone(),
                                dom_slug: dom_slug.clone(),
                                rel_path: rel_path.clone(),
                                display_name: display_name.clone(),
                            },
                            score: score + 50, // Slight preference for user notes on ties.
                            matched_line: Some(line_idx),
                            matched_page: None,
                            snippet: Some(line.trim().to_owned()),
                        });
                    }
                }
            }
        }

        // 2. Search all indexed PDF pages.
        if let Some(index) = viewer.search_index.as_ref() {
            for (page_num, lines) in index {
                for line in lines {
                    if let Some(score) = score_line(line) {
                        out.push(FuzzyMatch {
                            name: dom_title.clone(),
                            breadcrumb: format!("PDF p.{page_num}"),
                            entity: EntityRef::Pdf {
                                project_slug: project_slug.clone(),
                                dom_slug: dom_slug.clone(),
                                filename: dom_title.clone(),
                            },
                            score,
                            matched_line: None,
                            matched_page: Some(*page_num),
                            snippet: Some(line.trim().to_owned()),
                        });
                    }
                }
            }
        }

        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.matched_page.cmp(&b.matched_page))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.matched_line.cmp(&b.matched_line))
        });
        out.truncate(60);
        out
    }

    pub fn fuzzy_matches(&self) -> Vec<FuzzyMatch> {
        if self.focus_content_search {
            return self.focus_pdf_content_matches();
        }
        if self.global_search_only {
            return self.global_note_matches();
        }
        if self.fuzzy_input.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let Ok(projects) = self.repo.list_projects() else {
            return out;
        };
        for project in projects {
            let p_crumb = "projects".to_owned();
            if let Some(score) = fuzzy_score(&self.fuzzy_input, &project.name, &p_crumb) {
                out.push(FuzzyMatch {
                    name: project.name.clone(),
                    breadcrumb: p_crumb,
                    entity: EntityRef::Project {
                        slug: project.slug.clone(),
                        name: project.name.clone(),
                    },
                    score,
                    matched_line: None,
                    matched_page: None,
                    snippet: None,
                });
            }
            let Ok(doms) = self.repo.list_doms(&project.slug) else {
                continue;
            };
            for dom in doms {
                let pdf_name = dom.title.clone();
                let p_crumb = project.name.clone();
                let dom_crumb = format!("{} > {}", project.name, dom.title);
                if let Some(score) = fuzzy_score(&self.fuzzy_input, &pdf_name, &p_crumb) {
                    out.push(FuzzyMatch {
                        name: pdf_name.clone(),
                        breadcrumb: p_crumb,
                        entity: EntityRef::Pdf {
                            project_slug: project.slug.clone(),
                            dom_slug: dom.slug.clone(),
                            filename: pdf_name,
                        },
                        score,
                        matched_line: None,
                        matched_page: None,
                        snippet: None,
                    });
                }
                for rel_path in &dom.chapters {
                    let display_name = rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(rel_path.as_str())
                        .strip_suffix(".md")
                        .unwrap_or(rel_path.as_str())
                        .to_owned();
                    if let Some(score) = fuzzy_score(&self.fuzzy_input, &display_name, &dom_crumb) {
                        out.push(FuzzyMatch {
                            name: display_name.clone(),
                            breadcrumb: dom_crumb.clone(),
                            entity: EntityRef::Chapter {
                                project_slug: project.slug.clone(),
                                dom_slug: dom.slug.clone(),
                                rel_path: rel_path.clone(),
                                display_name,
                            },
                            score,
                            matched_line: None,
                            matched_page: None,
                            snippet: None,
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    pub fn focus_right_panel(&mut self) {
        self.focus = Focus::RightPanel;
        self.right_scroll = 0;
    }

    pub fn toggle_help(&mut self) {
        self.mode = match self.mode {
            Mode::Help => Mode::Normal,
            _ => Mode::Help,
        };
    }

    pub fn open_confirm_delete(&mut self, pending: PendingDelete) {
        self.pending_delete = Some(pending);
        self.mode = Mode::ConfirmDelete;
    }

    pub fn expand_project(&mut self, project_slug: &str) {
        self.expand_project_ancestors(project_slug);
    }

    /// Expands `project_slug` and all of its ancestor projects in the Browser tree.
    pub fn expand_project_ancestors(&mut self, project_slug: &str) {
        let mut cur = Some(project_slug.to_owned());
        let mut visited = HashSet::new();
        while let Some(slug) = cur {
            if !visited.insert(slug.clone()) {
                break;
            }
            self.expanded_projects.insert(slug.clone());
            cur = self
                .repo
                .load_project(&slug)
                .ok()
                .and_then(|p| p.parent);
        }
    }

    pub fn expand_dom(&mut self, project_slug: &str, dom_slug: &str) {
        self.expand_project_ancestors(project_slug);
        self.expanded_doms
            .insert((project_slug.to_owned(), dom_slug.to_owned()));
    }

    pub fn reload_tree(&mut self) -> Result<()> {
        let prev_entity = self.selected_entity();
        let all_projects = self.repo.list_projects()?;
        let mut nodes = Vec::new();
        self.push_project_nodes(&mut nodes, &all_projects, None, 0)?;

        self.nodes = nodes;
        if let Some(prev) = prev_entity
            && let Some(idx) = self.nodes.iter().position(|n| n.entity == prev)
        {
            self.cursor = idx;
        }
        self.clamp_cursor();
        self.refresh_preview();
        Ok(())
    }

    fn push_project_nodes(
        &self,
        nodes: &mut Vec<BrowserNode>,
        all_projects: &[crate::domain::Project],
        parent_slug: Option<&str>,
        depth: usize,
    ) -> Result<()> {
        for project in all_projects
            .iter()
            .filter(|p| p.parent.as_deref() == parent_slug)
        {
            let p_expanded = self.expanded_projects.contains(&project.slug);
            let has_children = all_projects
                .iter()
                .any(|c| c.parent.as_deref() == Some(project.slug.as_str()));
            let notes = self.repo.list_notes(&project.slug)?;
            let doms = self.repo.list_doms(&project.slug)?;
            nodes.push(BrowserNode {
                depth,
                expandable: has_children || !notes.is_empty() || !doms.is_empty(),
                expanded: p_expanded,
                entity: EntityRef::Project {
                    slug: project.slug.clone(),
                    name: project.name.clone(),
                },
            });

            if p_expanded {
                self.push_project_nodes(nodes, all_projects, Some(&project.slug), depth + 1)?;
                self.push_note_nodes(nodes, &project.slug, &notes, depth + 1);
                for dom in doms {
                    let key = (project.slug.clone(), dom.slug.clone());
                    let d_expanded = self.expanded_doms.contains(&key);
                    nodes.push(BrowserNode {
                        depth: depth + 1,
                        expandable: !dom.chapters.is_empty(),
                        expanded: d_expanded,
                        entity: EntityRef::Pdf {
                            project_slug: project.slug.clone(),
                            dom_slug: dom.slug.clone(),
                            filename: dom.title.clone(),
                        },
                    });

                    if d_expanded {
                        self.push_chapter_nodes(
                            nodes,
                            &project.slug,
                            &dom.slug,
                            &dom.chapters,
                            None,
                            depth + 2,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub fn selected_entity(&self) -> Option<EntityRef> {
        self.nodes.get(self.cursor).map(|n| n.entity.clone())
    }

    fn push_note_nodes(
        &self,
        nodes: &mut Vec<BrowserNode>,
        project_slug: &str,
        notes: &[crate::domain::Note],
        depth: usize,
    ) {
        for note in notes {
            let expanded = self
                .expanded_notes
                .contains(&(project_slug.to_owned(), note.rel_path.clone()));
            nodes.push(BrowserNode {
                depth,
                expandable: !note.children.is_empty(),
                expanded,
                entity: EntityRef::Note {
                    project_slug: project_slug.to_owned(),
                    rel_path: note.rel_path.clone(),
                    display_name: note
                        .display_name()
                        .strip_suffix(".md")
                        .unwrap_or(note.display_name())
                        .to_owned(),
                },
            });
            if expanded && !note.children.is_empty() {
                self.push_note_nodes(nodes, project_slug, &note.children, depth + 1);
            }
        }
    }

    pub fn selected_dom_context(&self) -> Option<(String, String)> {
        match self.selected_entity()? {
            EntityRef::Project { .. } | EntityRef::Note { .. } => None,
            EntityRef::Dom {
                project_slug, slug, ..
            } => Some((project_slug, slug)),
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            }
            | EntityRef::Chapter {
                project_slug,
                dom_slug,
                ..
            } => Some((project_slug, dom_slug)),
        }
    }

    pub fn select_project(&mut self, slug: &str) {
        if let Some(idx) = self.nodes.iter().position(|n| {
            matches!(&n.entity, EntityRef::Project { slug: s, .. } if s == slug)
        }) {
            self.cursor = idx;
            self.refresh_preview();
        }
    }

    fn push_chapter_nodes(
        &self,
        nodes: &mut Vec<BrowserNode>,
        project_slug: &str,
        dom_slug: &str,
        all_chapters: &[String],
        parent_rel: Option<&str>,
        depth: usize,
    ) {
        let all_set: HashSet<&str> = all_chapters.iter().map(String::as_str).collect();
        for rel_path in all_chapters {
            let effective_parent = crate::domain::chapter::parent_chapter_rel(rel_path)
                .filter(|p| all_set.contains(p.as_str()));
            if effective_parent.as_deref() != parent_rel {
                continue;
            }
            let has_children = all_chapters.iter().any(|c| {
                crate::domain::chapter::parent_chapter_rel(c).as_deref() == Some(rel_path.as_str())
            });
            let expanded = has_children
                && self.expanded_chapters.contains(&(
                    project_slug.to_owned(),
                    dom_slug.to_owned(),
                    rel_path.clone(),
                ));
            let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
            let display_name = file.strip_suffix(".md").unwrap_or(file).to_owned();
            nodes.push(BrowserNode {
                depth,
                expandable: has_children,
                expanded,
                entity: EntityRef::Chapter {
                    project_slug: project_slug.to_owned(),
                    dom_slug: dom_slug.to_owned(),
                    rel_path: rel_path.clone(),
                    display_name,
                },
            });
            if expanded {
                self.push_chapter_nodes(
                    nodes,
                    project_slug,
                    dom_slug,
                    all_chapters,
                    Some(rel_path.as_str()),
                    depth + 1,
                );
            }
        }
    }

    pub fn select_chapter(&mut self, project_slug: &str, dom_slug: &str, rel_path: &str) {
        // Ensure ancestor chapter notes are expanded so nested chapters are visible/selectable.
        let mut anc = crate::domain::chapter::parent_chapter_rel(rel_path);
        let mut changed = false;
        while let Some(parent) = anc {
            anc = crate::domain::chapter::parent_chapter_rel(&parent);
            if self.expanded_chapters.insert((
                project_slug.to_owned(),
                dom_slug.to_owned(),
                parent,
            )) {
                changed = true;
            }
        }
        if changed {
            let _ = self.reload_tree();
        }
        if let Some(idx) = self.nodes.iter().position(|n| {
            matches!(
                &n.entity,
                EntityRef::Chapter {
                    project_slug: p,
                    dom_slug: d,
                    rel_path: r,
                    ..
                } if p == project_slug && d == dom_slug && r == rel_path
            )
        }) {
            self.cursor = idx;
            self.refresh_preview();
        }
    }

    pub fn refresh_preview(&mut self) {
        self.cached_breadcrumb = self.target_breadcrumb();
        self.sync_live_note();
    }

    pub fn clamp_cursor(&mut self) {
        if self.nodes.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.nodes.len() {
            self.cursor = self.nodes.len() - 1;
        }
    }

    pub fn take_count(&mut self) -> usize {
        if self.count_buffer.is_empty() {
            return 1;
        }
        let parsed = self.count_buffer.parse::<usize>().unwrap_or(1).max(1);
        self.count_buffer.clear();
        parsed
    }

    pub fn move_down(&mut self, count: usize) {
        match self.focus {
            Focus::Browser => {
                if self.nodes.is_empty() {
                    return;
                }
                let max_idx = self.nodes.len() - 1;
                self.cursor = self.cursor.saturating_add(count).min(max_idx);
                self.refresh_preview();
            }
            Focus::LiveNote => {
                if let Some(ch) = self.live_note.as_mut() {
                    ch.move_down(count);
                }
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(viewer) = self.pdf_viewer.as_mut()
                {
                    match viewer.display_mode {
                        PdfDisplayMode::Text => {
                            if viewer.text_scroll < viewer.max_text_scroll {
                                viewer.text_scroll =
                                    viewer.text_scroll.saturating_add(count).min(viewer.max_text_scroll);
                            } else {
                                let target = viewer.current_page.saturating_add(1);
                                self.pdf_goto_page(target);
                            }
                        }
                        PdfDisplayMode::Image => {
                            if viewer.scroll_px < viewer.max_scroll_px {
                                let step = PDF_SCROLL_STEP_PX.saturating_mul(count as u32);
                                viewer.scroll_px =
                                    viewer.scroll_px.saturating_add(step).min(viewer.max_scroll_px);
                            } else {
                                let target = viewer.current_page.saturating_add(1);
                                self.pdf_goto_page(target);
                            }
                        }
                    }
                } else {
                    self.right_scroll = self.right_scroll.saturating_add(count);
                }
            }
        }
    }

    pub fn move_up(&mut self, count: usize) {
        match self.focus {
            Focus::Browser => {
                self.cursor = self.cursor.saturating_sub(count);
                self.refresh_preview();
            }
            Focus::LiveNote => {
                if let Some(ch) = self.live_note.as_mut() {
                    ch.move_up(count);
                }
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(viewer) = self.pdf_viewer.as_mut()
                {
                    match viewer.display_mode {
                        PdfDisplayMode::Text => {
                            if viewer.text_scroll > 0 {
                                viewer.text_scroll = viewer.text_scroll.saturating_sub(count);
                            } else if viewer.current_page > 1 {
                                let target = viewer.current_page.saturating_sub(1);
                                self.pdf_goto_page_with_pos(target, true);
                            }
                        }
                        PdfDisplayMode::Image => {
                            if viewer.scroll_px > 0 {
                                let step = PDF_SCROLL_STEP_PX.saturating_mul(count as u32);
                                viewer.scroll_px = viewer.scroll_px.saturating_sub(step);
                            } else if viewer.current_page > 1 {
                                let target = viewer.current_page.saturating_sub(1);
                                self.pdf_goto_page_with_pos(target, true);
                            }
                        }
                    }
                } else {
                    self.right_scroll = self.right_scroll.saturating_sub(count);
                }
            }
        }
    }

    pub fn jump_top(&mut self) {
        match self.focus {
            Focus::Browser => {
                self.cursor = 0;
                self.refresh_preview();
            }
            Focus::LiveNote => {
                if let Some(ch) = self.live_note.as_mut() {
                    ch.jump_top();
                }
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. }) {
                    let at_top = self
                        .pdf_viewer
                        .as_ref()
                        .is_some_and(|v| match v.display_mode {
                            PdfDisplayMode::Text => v.text_scroll == 0,
                            PdfDisplayMode::Image => v.scroll_px == 0,
                        });
                    if at_top {
                        self.pdf_goto_page(1);
                    } else if let Some(viewer) = self.pdf_viewer.as_mut() {
                        viewer.scroll_px = 0;
                        viewer.text_scroll = 0;
                    }
                } else {
                    self.right_scroll = 0;
                }
            }
        }
    }

    pub fn jump_bottom(&mut self) {
        match self.focus {
            Focus::Browser => {
                if !self.nodes.is_empty() {
                    self.cursor = self.nodes.len() - 1;
                    self.refresh_preview();
                }
            }
            Focus::LiveNote => {
                if let Some(ch) = self.live_note.as_mut() {
                    ch.jump_bottom();
                }
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(last) = self.pdf_viewer.as_ref().map(|v| v.page_count)
                {
                    let at_bottom = self
                        .pdf_viewer
                        .as_ref()
                        .is_some_and(|v| match v.display_mode {
                            PdfDisplayMode::Text => v.text_scroll >= v.max_text_scroll,
                            PdfDisplayMode::Image => v.scroll_px >= v.max_scroll_px,
                        });
                    if at_bottom {
                        self.pdf_goto_page(last);
                    } else if let Some(viewer) = self.pdf_viewer.as_mut() {
                        viewer.scroll_px = viewer.max_scroll_px;
                        viewer.text_scroll = viewer.max_text_scroll;
                    }
                }
            }
        }
    }

    /// Returns the inclusive `(start, end)` Browser row range selected in Visual / VisualBlock mode.
    pub fn browser_visual_range(&self) -> Option<(usize, usize)> {
        if !matches!(self.mode, Mode::Visual | Mode::VisualBlock) {
            return None;
        }
        let anchor = self.visual_anchor?;
        if self.nodes.is_empty() {
            return None;
        }
        let max_idx = self.nodes.len() - 1;
        let a = anchor.min(max_idx);
        let b = self.cursor.min(max_idx);
        Some((a.min(b), a.max(b)))
    }

    fn expand_or_open_current(&mut self, from_enter: bool) {
        let Some(entity) = self.selected_entity() else {
            return;
        };
        match entity {
            EntityRef::Project { slug, .. } => {
                if from_enter {
                    if !self.expanded_projects.remove(&slug) {
                        self.expanded_projects.insert(slug);
                    }
                } else {
                    self.expanded_projects.insert(slug);
                }
                let _ = self.reload_tree();
            }
            EntityRef::Note {
                project_slug,
                rel_path,
                ..
            } => {
                let key = (project_slug.clone(), rel_path.clone());
                let has_children = self.nodes.get(self.cursor).is_some_and(|n| n.expandable);
                if has_children {
                    if from_enter {
                        if !self.expanded_notes.remove(&key) {
                            self.expanded_notes.insert(key);
                        }
                    } else {
                        self.expanded_notes.insert(key);
                    }
                    let _ = self.reload_tree();
                } else if from_enter {
                    self.edit_selected_entity();
                }
            }
            EntityRef::Dom {
                project_slug, slug, ..
            } => {
                let key = (project_slug, slug);
                if from_enter {
                    if !self.expanded_doms.remove(&key) {
                        self.expanded_doms.insert(key);
                    }
                } else {
                    self.expanded_doms.insert(key);
                }
                let _ = self.reload_tree();
            }
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            } => {
                let key = (project_slug, dom_slug);
                if from_enter {
                    if !self.expanded_doms.remove(&key) {
                        self.expanded_doms.insert(key);
                    }
                } else {
                    self.expanded_doms.insert(key);
                }
                let _ = self.reload_tree();
            }
            EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                display_name,
            } => {
                let key = (project_slug.clone(), dom_slug.clone(), rel_path.clone());
                let has_children = self.nodes.get(self.cursor).is_some_and(|n| n.expandable);
                if has_children {
                    if from_enter {
                        if !self.expanded_chapters.remove(&key) {
                            self.expanded_chapters.insert(key);
                        }
                    } else {
                        self.expanded_chapters.insert(key);
                    }
                    let _ = self.reload_tree();
                } else if from_enter {
                    self.open_chapter_in_pdf(&project_slug, &dom_slug, &rel_path, &display_name);
                    self.show_floating_browser = false;
                    self.focus = Focus::RightPanel;
                }
            }
        }
    }

    /// Opens the chapter's DOM PDF (if not already open) and jumps directly to the
    /// chapter's starting page resolved from frontmatter `page:` or its first underline link.
    pub fn open_chapter_in_pdf(
        &mut self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
        display_name: &str,
    ) {
        self.record_current_chapter_save_point();
        let saved_point = self
            .repo
            .load_dom(project_slug, dom_slug)
            .ok()
            .and_then(|dom| dom.save_point(rel_path).cloned());
        let content = self
            .repo
            .load_chapter(project_slug, dom_slug, rel_path)
            .unwrap_or_default();
        let annotations = self.repo.load_annotations(project_slug, dom_slug).ok();
        let resolved = resolve_chapter_page(&content, annotations.as_ref());
        let range = self.chapter_page_range(project_slug, dom_slug, rel_path);
        let valid_pdf_save_point = saved_point.as_ref().filter(|sp| {
            range.is_none_or(|(start, end)| sp.page >= start && sp.page <= end)
        });
        let target_page = valid_pdf_save_point
            .map(|s| s.page.max(1))
            .or(resolved)
            .unwrap_or(1);

        let already_open = matches!(self.right_panel, RightPanelView::OpenDom { .. })
            && self
                .pdf_viewer
                .as_ref()
                .is_some_and(|v| v.project_slug == project_slug && v.dom_slug == dom_slug);
        if !already_open {
            self.open_dom_pdf(project_slug, dom_slug);
            self.select_chapter(project_slug, dom_slug, rel_path);
        }
        self.pdf_goto_page(target_page);
        if let Some(sp) = valid_pdf_save_point
            && let Some(viewer) = self.pdf_viewer.as_mut()
        {
            viewer.scroll_px = sp.scroll_px;
            viewer.text_scroll = sp.text_scroll;
            viewer.last_slice_key = None;
        }
        self.last_opened_chapter = Some((
            project_slug.to_owned(),
            dom_slug.to_owned(),
            rel_path.to_owned(),
        ));
        if let Ok(ch_content) = self.repo.load_chapter(project_slug, dom_slug, rel_path) {
            let mut note_ed = ChapterEditor::new(
                project_slug.to_owned(),
                dom_slug.to_owned(),
                rel_path.to_owned(),
                &ch_content,
            );
            if let Some(sp) = saved_point.as_ref() {
                note_ed.row = sp.note_row.min(note_ed.lines.len().saturating_sub(1));
            }
            self.live_note = Some(note_ed);
        }
        self.focus = Focus::RightPanel;

        let total = self
            .pdf_viewer
            .as_ref()
            .map(|v| v.page_count)
            .unwrap_or(target_page);
        if resolved.is_some() {
            self.status = None;
        } else {
            self.set_status(
                StatusLevel::Info,
                format!("Opened '{display_name}' (no page metadata — showing page 1/{total})"),
            );
        }
    }

    fn collapse_current(&mut self) {
        let Some(entity) = self.selected_entity() else {
            return;
        };
        match entity {
            EntityRef::Project { slug, .. } => {
                if !self.expanded_projects.remove(&slug) {
                    if let Ok(proj) = self.repo.load_project(&slug)
                        && let Some(parent_slug) = proj.parent
                    {
                        self.select_project(&parent_slug);
                    }
                } else {
                    let _ = self.reload_tree();
                }
            }
            EntityRef::Dom {
                project_slug, slug, ..
            } => {
                if !self.expanded_doms.remove(&(project_slug.clone(), slug)) {
                    // Jump back to parent project if already collapsed.
                    self.select_project(&project_slug);
                } else {
                    let _ = self.reload_tree();
                }
            }
            EntityRef::Note {
                project_slug,
                rel_path,
                ..
            } => {
                if !self
                    .expanded_notes
                    .remove(&(project_slug.clone(), rel_path.clone()))
                {
                    let parent_rel = rel_path.rsplit_once('/').and_then(|(dir, _)| {
                        let candidate = format!("{dir}.md");
                        if candidate == "notes.md" {
                            None
                        } else {
                            Some(candidate)
                        }
                    });
                    if let Some(parent) = parent_rel {
                        self.select_note(&project_slug, &parent);
                    } else {
                        self.select_project(&project_slug);
                    }
                } else {
                    let _ = self.reload_tree();
                }
            }
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            } => {
                if !self.expanded_doms.remove(&(project_slug.clone(), dom_slug)) {
                    // Jump back to parent project if chapters are already collapsed.
                    self.select_project(&project_slug);
                } else {
                    let _ = self.reload_tree();
                }
            }
            EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            } => {
                if self.expanded_chapters.remove(&(
                    project_slug.clone(),
                    dom_slug.clone(),
                    rel_path.clone(),
                )) {
                    let _ = self.reload_tree();
                } else if let Some(parent_rel) =
                    crate::domain::chapter::parent_chapter_rel(&rel_path)
                    && self.nodes.iter().any(|n| {
                        matches!(
                            &n.entity,
                            EntityRef::Chapter {
                                project_slug: p,
                                dom_slug: d,
                                rel_path: r,
                                ..
                            } if p == &project_slug && d == &dom_slug && r == &parent_rel
                        )
                    })
                {
                    self.select_chapter(&project_slug, &dom_slug, &parent_rel);
                } else {
                    self.select_pdf(&project_slug, &dom_slug);
                }
            }
        }
    }

    fn execute_confirmed_delete(&mut self) {
        let Some(pending) = self.pending_delete.take() else {
            self.mode = Mode::Normal;
            return;
        };
        self.mode = Mode::Normal;

        let result = match pending.target {
            DeleteTarget::Entity(entity) => match entity {
                EntityRef::Project { slug, name } => {
                    self.expanded_projects.remove(&slug);
                    self.expanded_notes.retain(|(p, _)| p != &slug);
                    self.expanded_doms.retain(|(p, _)| p != &slug);
                    self.expanded_chapters.retain(|(p, _, _)| p != &slug);
                    self.repo
                        .delete_project(&slug)
                        .map(|()| format!("Deleted project '{name}'"))
                }
                EntityRef::Note {
                    project_slug,
                    rel_path,
                    ..
                } => {
                    self.expanded_notes.retain(|(p, r)| {
                        !(p == &project_slug
                            && (r == &rel_path
                                || r.starts_with(crate::domain::note_child_dir_rel(&rel_path))))
                    });
                    self.repo
                        .delete_note(&project_slug, &rel_path)
                        .map(|()| format!("Deleted note '{rel_path}'"))
                }
                EntityRef::Dom {
                    project_slug,
                    slug,
                    title,
                } => {
                    self.expanded_doms
                        .remove(&(project_slug.clone(), slug.clone()));
                    self.expanded_chapters
                        .retain(|(p, d, _)| !(p == &project_slug && d == &slug));
                    self.repo
                        .delete_dom(&project_slug, &slug)
                        .map(|()| format!("Deleted DOM '{title}'"))
                }
                EntityRef::Pdf {
                    project_slug,
                    dom_slug,
                    ..
                } => {
                    self.expanded_doms
                        .remove(&(project_slug.clone(), dom_slug.clone()));
                    self.repo
                        .delete_dom(&project_slug, &dom_slug)
                        .map(|()| format!("Deleted DOM '{dom_slug}'"))
                }
                EntityRef::Chapter {
                    project_slug,
                    dom_slug,
                    rel_path,
                    ..
                } => {
                    let child_prefix = format!(
                        "{}/",
                        crate::domain::chapter::chapter_child_dir_rel(&rel_path)
                    );
                    self.expanded_chapters.retain(|(p, d, r)| {
                        !(p == &project_slug
                            && d == &dom_slug
                            && (r == &rel_path || r.starts_with(&child_prefix)))
                    });
                    self.repo
                        .delete_chapter(&project_slug, &dom_slug, &rel_path)
                        .map(|()| format!("Deleted chapter '{rel_path}'"))
                }
            },
            DeleteTarget::Batch(entities) => {
                let mut deleted_projects: HashSet<String> = HashSet::new();
                let mut deleted_doms: HashSet<(String, String)> = HashSet::new();
                let mut deleted_count = 0usize;
                let mut first_err: Option<crate::error::StorageError> = None;

                // Delete in safe child -> parent order: chapters, then DOMs/PDFs, then projects.
                for entity in &entities {
                    if let EntityRef::Note {
                        project_slug,
                        rel_path,
                        ..
                    } = entity
                    {
                        self.expanded_notes.retain(|(p, r)| {
                            !(p == project_slug
                                && (r == rel_path
                                    || r.starts_with(crate::domain::note_child_dir_rel(rel_path))))
                        });
                        match self.repo.delete_note(project_slug, rel_path) {
                            Ok(()) => deleted_count += 1,
                            Err(err) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                }
                for entity in &entities {
                    if let EntityRef::Chapter {
                        project_slug,
                        dom_slug,
                        rel_path,
                        ..
                    } = entity
                    {
                        let child_prefix = format!(
                            "{}/",
                            crate::domain::chapter::chapter_child_dir_rel(rel_path)
                        );
                        self.expanded_chapters.retain(|(p, d, r)| {
                            !(p == project_slug
                                && d == dom_slug
                                && (r == rel_path || r.starts_with(&child_prefix)))
                        });
                        match self.repo.delete_chapter(project_slug, dom_slug, rel_path) {
                            Ok(()) => deleted_count += 1,
                            Err(err) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                }
                for entity in &entities {
                    match entity {
                        EntityRef::Dom {
                            project_slug, slug, ..
                        } => {
                            let key = (project_slug.clone(), slug.clone());
                            if deleted_doms.insert(key.clone()) {
                                self.expanded_doms.remove(&key);
                                match self.repo.delete_dom(project_slug, slug) {
                                    Ok(()) => deleted_count += 1,
                                    Err(err) => {
                                        if first_err.is_none() {
                                            first_err = Some(err);
                                        }
                                    }
                                }
                            }
                        }
                        EntityRef::Pdf {
                            project_slug,
                            dom_slug,
                            ..
                        } => {
                            let key = (project_slug.clone(), dom_slug.clone());
                            if deleted_doms.insert(key.clone()) {
                                self.expanded_doms.remove(&key);
                                match self.repo.delete_dom(project_slug, dom_slug) {
                                    Ok(()) => deleted_count += 1,
                                    Err(err) => {
                                        if first_err.is_none() {
                                            first_err = Some(err);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                for entity in &entities {
                    if let EntityRef::Project { slug, .. } = entity
                        && deleted_projects.insert(slug.clone())
                    {
                        self.expanded_projects.remove(slug);
                        self.expanded_doms.retain(|(p, _)| p != slug);
                        match self.repo.delete_project(slug) {
                            Ok(()) => deleted_count += 1,
                            Err(err) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                }

                match first_err {
                    Some(err) if deleted_count == 0 => Err(err),
                    Some(err) => Ok(format!("Deleted {deleted_count} item(s) (warning: {err})")),
                    None => Ok(format!("Deleted {deleted_count} item(s)")),
                }
            }
            DeleteTarget::Underline {
                project_slug,
                dom_slug,
                underline_id,
                ..
            } => self
                .repo
                .delete_underline(&project_slug, &dom_slug, &underline_id, true)
                .map(|(_, stripped)| {
                    if let Some(v) = self.pdf_viewer.as_mut()
                        && v.annotate.active_underline_id.as_deref() == Some(underline_id.as_str())
                    {
                        v.annotate.active_underline_id = None;
                    }
                    if let Some(v) = self.pdf_viewer.as_mut() {
                        v.invalidate_protocol_cache();
                    }
                    self.reload_pdf_page_image();
                    if stripped > 0 {
                        format!("Deleted underline '{underline_id}' and stripped {stripped} link(s)")
                    } else {
                        format!("Deleted underline '{underline_id}'")
                    }
                }),
        };

        match result {
            Ok(msg) => {
                if let Err(err) = self.reload_tree() {
                    self.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                } else {
                    self.trigger_auto_sync();
                    self.set_status(StatusLevel::Info, msg);
                }
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    pub fn handle_key_event(&mut self, key: KeyEvent) {
        match self.mode {
            Mode::Normal => self.handle_normal_key(key),
            Mode::Command => self.handle_command_key(key),
            Mode::FuzzySearch => self.handle_fuzzy_key(key),
            Mode::Visual | Mode::VisualBlock => self.handle_browser_visual_key(key),
            Mode::ConfirmDelete => self.handle_confirm_key(key),
            Mode::ConfirmPaste => self.handle_confirm_paste_key(key),
            Mode::ConfirmQuit => self.handle_confirm_quit_key(key),
            Mode::Help => self.handle_help_key(key),
        }
    }

    fn handle_browser_visual_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('q')) {
            if self.mode == Mode::VisualBlock {
                self.visual_anchor = None;
                self.mode = Mode::Normal;
            } else {
                self.mode = Mode::VisualBlock;
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.visual_anchor = None;
                self.pending_g = false;
                self.count_buffer.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Char('v') if self.mode == Mode::Visual => {
                self.visual_anchor = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Char('v') => {
                self.mode = Mode::Visual;
            }
            KeyCode::Char(d) if d.is_ascii_digit() => {
                if d != '0' || !self.count_buffer.is_empty() {
                    self.count_buffer.push(d);
                    self.pending_g = false;
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.pending_g = false;
                let count = self.take_count();
                self.move_down(count);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.pending_g = false;
                let count = self.take_count();
                self.move_up(count);
            }
            KeyCode::Char('g') => {
                if self.pending_g {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.jump_top();
                } else {
                    self.pending_g = true;
                }
            }
            KeyCode::Char('G') => {
                self.pending_g = false;
                self.count_buffer.clear();
                self.jump_bottom();
            }
            KeyCode::Char('o') => {
                if let Some(anchor) = self.visual_anchor.as_mut() {
                    std::mem::swap(anchor, &mut self.cursor);
                    self.refresh_preview();
                }
            }
            KeyCode::Char('y') => {
                let Some((start, end)) = self.browser_visual_range() else {
                    self.visual_anchor = None;
                    self.mode = Mode::Normal;
                    return;
                };
                let entities: Vec<EntityRef> = self.nodes[start..=end]
                    .iter()
                    .map(|n| n.entity.clone())
                    .collect();
                self.visual_anchor = None;
                self.pending_g = false;
                self.count_buffer.clear();
                self.mode = Mode::Normal;
                self.yank_browser_entities(entities);
            }
            KeyCode::Char('p') => {
                self.visual_anchor = None;
                self.pending_g = false;
                self.count_buffer.clear();
                self.mode = Mode::Normal;
                self.request_browser_paste();
            }
            KeyCode::Char('d') | KeyCode::Char('x') => {
                let Some((start, end)) = self.browser_visual_range() else {
                    self.visual_anchor = None;
                    self.mode = Mode::Normal;
                    return;
                };
                let entities: Vec<EntityRef> = self.nodes[start..=end]
                    .iter()
                    .map(|n| n.entity.clone())
                    .collect();
                let count = entities.len();
                self.visual_anchor = None;
                self.open_confirm_delete(PendingDelete {
                    target: DeleteTarget::Batch(entities),
                    prompt: format!("Delete {count} selected item(s)? [y/N]"),
                });
            }
            _ => {
                self.pending_g = false;
            }
        }
    }

    fn handle_confirm_quit_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.mode = Mode::Normal;
                self.should_quit = true;
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                self.save_active_editor();
                self.mode = Mode::Normal;
                if !self.is_dirty() {
                    self.should_quit = true;
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.set_status(StatusLevel::Info, "Quit cancelled");
            }
            _ => {}
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            let readonly_pdf = self.focus == Focus::RightPanel
                && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                && !self.pdf_viewer.as_ref().is_some_and(|v| v.annotate.active);
            match key.code {
                KeyCode::Char('d') if !readonly_pdf => {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.move_down(5);
                    return;
                }
                KeyCode::Char('u') if !readonly_pdf => {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.move_up(5);
                    return;
                }
                KeyCode::Char('d') | KeyCode::Char('u') if readonly_pdf => {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    return;
                }
                KeyCode::Char('q') if self.focus == Focus::Browser => {
                    if !self.nodes.is_empty() {
                        self.pending_g = false;
                        self.pending_f = false;
                        self.count_buffer.clear();
                        self.visual_anchor = Some(self.cursor);
                        self.mode = Mode::VisualBlock;
                    }
                    return;
                }
                _ => {}
            }
        }

        // Route keys to floating chapter Browser popup when open in Focus Mode.
        if self.is_focus_mode() && self.show_floating_browser && self.focus == Focus::Browser {
            self.handle_floating_browser_key(key);
            return;
        }

        // Route keys to left-column note/chapter editor when editing in Focus Mode.
        if self.focus == Focus::LiveNote && self.is_editing_in_focus_mode() {
            self.handle_right_editor_key(key);
            return;
        }

        // Route keys to left-panel Live Note view when focused (works with or without a PDF open).
        if self.focus == Focus::LiveNote && self.is_note_in_left_panel() {
            self.handle_live_note_key(key);
            return;
        }

        // Route keys to active right-panel editor when focused.
        if self.focus == Focus::RightPanel
            && matches!(self.right_panel, RightPanelView::Edit)
            && self.active_editor.is_some()
        {
            self.handle_right_editor_key(key);
            return;
        }

        // Route span/underline keys when PDF annotate mode is active and focused.
        if self.focus == Focus::RightPanel
            && matches!(self.right_panel, RightPanelView::OpenDom { .. })
            && self.pdf_viewer.as_ref().is_some_and(|v| v.annotate.active)
        {
            if self.handle_pdf_annotate_key(key) {
                return;
            }
        }

        let readonly_pdf = self.focus == Focus::RightPanel
            && matches!(self.right_panel, RightPanelView::OpenDom { .. })
            && !self.pdf_viewer.as_ref().is_some_and(|v| v.annotate.active);

        if !matches!(key.code, KeyCode::Char('d')) {
            self.pending_d = false;
        }
        if !matches!(key.code, KeyCode::Char('y')) {
            self.pending_y = false;
        }

        match key.code {
            KeyCode::Char('/') => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.command_input = "/".to_owned();
                self.command_cursor = 1;
                self.history_index = None;
                self.mode = Mode::Command;
            }
            KeyCode::Char(':') => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.command_input = ":".to_owned();
                self.command_cursor = 1;
                self.history_index = None;
                self.mode = Mode::Command;
            }
            KeyCode::Char('f') => {
                self.pending_g = false;
                self.count_buffer.clear();
                if self.pending_f {
                    self.pending_f = false;
                    self.open_fuzzy_finder();
                } else {
                    self.pending_f = true;
                }
            }
            KeyCode::Char(d) if d.is_ascii_digit() => {
                self.pending_f = false;
                // Leading '0' does not start a count in Vim.
                if d != '0' || !self.count_buffer.is_empty() {
                    self.count_buffer.push(d);
                    self.pending_g = false;
                }
            }
            KeyCode::Char('j') => {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                self.move_down(count);
            }
            KeyCode::Down => {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page)
                {
                    self.pdf_goto_page(current.saturating_add(count));
                } else {
                    self.move_down(count);
                }
            }
            KeyCode::Char('k') => {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                self.move_up(count);
            }
            KeyCode::Up => {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page)
                {
                    if current > 1 {
                        self.pdf_goto_page_with_pos(current.saturating_sub(count), true);
                    }
                } else {
                    self.move_up(count);
                }
            }
            KeyCode::PageDown => {
                self.pending_g = false;
                self.pending_f = false;
                if readonly_pdf {
                    self.count_buffer.clear();
                    return;
                }
                let count = self.take_count();
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page)
                {
                    self.pdf_goto_page(current.saturating_add(count));
                } else {
                    self.move_down(count);
                }
            }
            KeyCode::PageUp => {
                self.pending_g = false;
                self.pending_f = false;
                if readonly_pdf {
                    self.count_buffer.clear();
                    return;
                }
                let count = self.take_count();
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page)
                {
                    if current > 1 {
                        self.pdf_goto_page_with_pos(current.saturating_sub(count), true);
                    }
                } else {
                    self.move_up(count);
                }
            }
            KeyCode::Char(']')
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && !readonly_pdf =>
            {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                if let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page) {
                    self.pdf_goto_page(current.saturating_add(count));
                }
            }
            KeyCode::Char('[')
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && !readonly_pdf =>
            {
                self.pending_g = false;
                self.pending_f = false;
                let count = self.take_count();
                if let Some(current) = self.pdf_viewer.as_ref().map(|v| v.current_page) {
                    self.pdf_goto_page(current.saturating_sub(count));
                }
            }
            KeyCode::Char('t')
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. }) =>
            {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.toggle_pdf_display_mode();
            }
            KeyCode::Char('+') | KeyCode::Char('=')
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. }) =>
            {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.adjust_pdf_zoom(PDF_ZOOM_STEP_PCT as i16);
            }
            KeyCode::Char('-')
                if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. }) =>
            {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.adjust_pdf_zoom(-(PDF_ZOOM_STEP_PCT as i16));
            }
            KeyCode::Char('q') => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                if self.focus == Focus::RightPanel && self.has_open_pdf() {
                    self.close_right_panel();
                } else if self.focus == Focus::Browser {
                    self.request_quit();
                }
            }
            KeyCode::Char('g') => {
                self.pending_f = false;
                if readonly_pdf {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    return;
                }
                if self.pending_g {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.jump_top();
                } else {
                    self.pending_g = true;
                }
            }
            KeyCode::Char('d') if self.focus == Focus::Browser => {
                self.pending_g = false;
                self.pending_f = false;
                if self.pending_d {
                    self.pending_d = false;
                    self.count_buffer.clear();
                    if let Some(entity) = self.selected_entity() {
                        self.open_confirm_delete(PendingDelete::from_entity(entity));
                    }
                } else {
                    self.pending_d = true;
                }
            }
            KeyCode::Char('y') if self.focus == Focus::Browser => {
                self.pending_g = false;
                self.pending_f = false;
                if self.pending_y {
                    self.pending_y = false;
                    self.count_buffer.clear();
                    if let Some(entity) = self.selected_entity() {
                        self.yank_browser_entities(vec![entity]);
                    }
                } else {
                    self.pending_y = true;
                }
            }
            KeyCode::Char('p') if self.focus == Focus::Browser => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.request_browser_paste();
            }
            KeyCode::Char('G') => {
                self.pending_g = false;
                self.pending_f = false;
                self.pending_d = false;
                self.count_buffer.clear();
                if readonly_pdf {
                    return;
                }
                self.jump_bottom();
            }
            KeyCode::Char('v') if self.focus == Focus::Browser => {
                if !self.nodes.is_empty() {
                    self.pending_g = false;
                    self.pending_f = false;
                    self.count_buffer.clear();
                    self.visual_anchor = Some(self.cursor);
                    self.mode = Mode::Visual;
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                if self.focus == Focus::Browser {
                    self.expand_or_open_current(false);
                }
            }
            KeyCode::Enter => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                if self.focus == Focus::Browser {
                    self.expand_or_open_current(true);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                if self.focus == Focus::Browser {
                    self.collapse_current();
                }
            }
            KeyCode::Tab => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                if self.has_right_panel() {
                    let left_focus = if self.is_note_in_left_panel() {
                        Focus::LiveNote
                    } else {
                        Focus::Browser
                    };
                    self.show_floating_browser = false;
                    self.focus = match self.focus {
                        Focus::RightPanel => left_focus,
                        _ => Focus::RightPanel,
                    };
                } else {
                    self.focus = if self.is_note_in_left_panel() {
                        Focus::LiveNote
                    } else {
                        Focus::Browser
                    };
                }
            }
            KeyCode::Char('n') if self.has_open_pdf() && readonly_pdf => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.step_focus_search_match(true);
            }
            KeyCode::Char('N') if self.has_open_pdf() && readonly_pdf => {
                self.pending_g = false;
                self.pending_f = false;
                self.count_buffer.clear();
                self.step_focus_search_match(false);
            }
            KeyCode::Esc => {
                let had_pending = self.pending_g
                    || self.pending_f
                    || self.pending_d
                    || !self.count_buffer.is_empty();
                self.pending_g = false;
                self.pending_f = false;
                self.pending_d = false;
                self.count_buffer.clear();
                if !had_pending {
                    if self.show_floating_browser {
                        self.show_floating_browser = false;
                        self.focus = if self.is_note_in_left_panel() {
                            Focus::LiveNote
                        } else {
                            Focus::RightPanel
                        };
                    } else if self.update_notice.is_some() && !self.update_notice_dismissed {
                        self.update_notice_dismissed = true;
                    } else if self.has_right_panel() {
                        self.close_right_panel();
                    }
                }
            }
            _ => {
                self.pending_g = false;
                self.pending_f = false;
                self.pending_d = false;
            }
        }
    }

    fn handle_fuzzy_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                let return_focus = if self.focus_content_search {
                    Some(self.search_return_focus)
                } else {
                    None
                };
                self.fuzzy_input.clear();
                self.fuzzy_cursor = 0;
                self.fuzzy_selected = 0;
                self.global_search_only = false;
                self.focus_content_search = false;
                self.mode = Mode::Normal;
                if let Some(f) = return_focus {
                    self.focus = f;
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                let len = self.fuzzy_matches().len();
                if len > 0 {
                    self.fuzzy_selected = (self.fuzzy_selected + 1) % len;
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                let len = self.fuzzy_matches().len();
                if len > 0 {
                    self.fuzzy_selected = (self.fuzzy_selected + len - 1) % len;
                }
            }
            KeyCode::Enter => {
                let is_focus_search = self.focus_content_search;
                let return_focus = self.search_return_focus;
                let is_global_search = self.global_search_only;
                let query = self.fuzzy_input.trim().to_owned();
                let matches = self.fuzzy_matches();
                if let Some(selected) = matches.get(self.fuzzy_selected).cloned() {
                    if is_focus_search {
                        let chosen_idx = self.fuzzy_selected.min(matches.len().saturating_sub(1));
                        self.last_focus_search_matches = matches;
                        self.last_focus_search_idx = chosen_idx;
                        self.last_focus_search_query = query.clone();
                        self.jump_to_focus_search_match(&selected, &query, return_focus);
                        self.fuzzy_input.clear();
                        self.fuzzy_cursor = 0;
                        self.fuzzy_selected = 0;
                        self.global_search_only = false;
                        self.focus_content_search = false;
                        self.mode = Mode::Normal;
                        return;
                    }
                    match &selected.entity {
                        EntityRef::Project { slug, .. } => {
                            let _ = self.reload_tree();
                            self.select_project(slug);
                        }
                        EntityRef::Dom {
                            project_slug, slug, ..
                        } => {
                            self.expand_project(project_slug);
                            let _ = self.reload_tree();
                            if let Some(idx) = self.nodes.iter().position(|n| {
                                matches!(
                                    &n.entity,
                                    EntityRef::Dom {
                                        project_slug: p,
                                        slug: d,
                                        ..
                                    } if p == project_slug && d == slug
                                )
                            }) {
                                self.cursor = idx;
                                self.refresh_preview();
                            }
                        }
                        EntityRef::Pdf {
                            project_slug,
                            dom_slug,
                            ..
                        } => {
                            self.expand_dom(project_slug, dom_slug);
                            let _ = self.reload_tree();
                            self.select_pdf(project_slug, dom_slug);
                        }
                        EntityRef::Note {
                            project_slug,
                            rel_path,
                            ..
                        } => {
                            self.expand_project(project_slug);
                            let _ = self.reload_tree();
                            self.select_note(project_slug, rel_path);
                        }
                        EntityRef::Chapter {
                            project_slug,
                            dom_slug,
                            rel_path,
                            ..
                        } => {
                            self.expand_dom(project_slug, dom_slug);
                            let _ = self.reload_tree();
                            self.select_chapter(project_slug, dom_slug, rel_path);
                        }
                    }
                    if is_global_search
                        && let Some(line_idx) = selected.matched_line
                    {
                        self.edit_selected_entity();
                        if let Some(req) = self.pending_external_edit.as_mut() {
                            req.line = Some(line_idx + 1);
                        }
                    } else {
                        self.focus = Focus::Browser;
                    }
                }
                self.fuzzy_input.clear();
                self.fuzzy_cursor = 0;
                self.fuzzy_selected = 0;
                self.global_search_only = false;
                self.focus_content_search = false;
                self.mode = Mode::Normal;
            }
            KeyCode::Backspace => {
                if self.fuzzy_cursor > 0 {
                    let idx = byte_index_at_char(&self.fuzzy_input, self.fuzzy_cursor - 1);
                    self.fuzzy_input.remove(idx);
                    self.fuzzy_cursor -= 1;
                    self.fuzzy_selected = 0;
                }
            }
            KeyCode::Delete => {
                let len = self.fuzzy_input.chars().count();
                if self.fuzzy_cursor < len {
                    let idx = byte_index_at_char(&self.fuzzy_input, self.fuzzy_cursor);
                    self.fuzzy_input.remove(idx);
                    self.fuzzy_selected = 0;
                }
            }
            KeyCode::Left => {
                self.fuzzy_cursor = self.fuzzy_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let len = self.fuzzy_input.chars().count();
                self.fuzzy_cursor = (self.fuzzy_cursor + 1).min(len);
            }
            KeyCode::Home => {
                self.fuzzy_cursor = 0;
            }
            KeyCode::End => {
                self.fuzzy_cursor = self.fuzzy_input.chars().count();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let idx = byte_index_at_char(&self.fuzzy_input, self.fuzzy_cursor);
                self.fuzzy_input.insert(idx, c);
                self.fuzzy_cursor += 1;
                self.fuzzy_selected = 0;
            }
            _ => {}
        }
    }

    fn jump_to_focus_search_match(
        &mut self,
        selected: &FuzzyMatch,
        query: &str,
        return_focus: Focus,
    ) {
        self.record_current_chapter_save_point();
        if let Some(page_num) = selected.matched_page {
            self.pdf_goto_page(page_num);
            self.focus = Focus::RightPanel;
        } else if let EntityRef::Chapter {
            project_slug,
            dom_slug,
            rel_path,
            display_name,
        } = &selected.entity
        {
            if return_focus == Focus::LiveNote {
                if let Ok(content) = self.repo.load_chapter(project_slug, dom_slug, rel_path) {
                    let mut note_ed = ChapterEditor::new(
                        project_slug.clone(),
                        dom_slug.clone(),
                        rel_path.clone(),
                        &content,
                    );
                    if let Some(line_idx) = selected.matched_line {
                        note_ed.row = line_idx.min(note_ed.lines.len().saturating_sub(1));
                    }
                    note_ed.search_query = query.to_owned();
                    self.live_note = Some(note_ed);
                }
                self.last_opened_chapter = Some((
                    project_slug.clone(),
                    dom_slug.clone(),
                    rel_path.clone(),
                ));
                self.focus = Focus::LiveNote;
            } else {
                self.open_chapter_in_pdf(project_slug, dom_slug, rel_path, display_name);
                if let Some(live) = self.live_note.as_mut()
                    && let Some(line_idx) = selected.matched_line
                {
                    live.row = line_idx.min(live.lines.len().saturating_sub(1));
                    live.search_query = query.to_owned();
                }
                self.focus = return_focus;
            }
        } else {
            self.focus = return_focus;
        }
    }

    /// Steps to the next (`forward == true`) or previous Focus Mode `Ctrl-F` match, wrapping around.
    pub fn step_focus_search_match(&mut self, forward: bool) {
        let len = self.last_focus_search_matches.len();
        if len == 0 {
            return;
        }
        let next_idx = if forward {
            (self.last_focus_search_idx + 1) % len
        } else {
            (self.last_focus_search_idx + len - 1) % len
        };
        self.last_focus_search_idx = next_idx;
        let selected = self.last_focus_search_matches[next_idx].clone();
        let query = self.last_focus_search_query.clone();
        let return_focus = if self.focus == Focus::LiveNote {
            Focus::LiveNote
        } else {
            Focus::RightPanel
        };
        self.jump_to_focus_search_match(&selected, &query, return_focus);
    }

    /// Returns `(command_prefix_with_space, arg_slice)` when typing a Create command that
    /// supports 1-level-at-a-time inline suggestions (`/project `, `/pdf `, or `/note `).
    pub fn create_command_prefix_and_arg(&self) -> Option<(&'static str, &str)> {
        let trimmed = self.command_input.trim_start();
        if let Some(a) = trimmed.strip_prefix("/project ") {
            Some(("/project ", a))
        } else if let Some(a) = trimmed.strip_prefix("/pdf ") {
            Some(("/pdf ", a))
        } else if let Some(a) = trimmed.strip_prefix("/note ") {
            Some(("/note ", a))
        } else {
            None
        }
    }

    /// Returns the argument slice when typing a Create command that supports 1-level-at-a-time
    /// inline suggestions (`/project <arg>`, `/pdf <arg>`, or `/note <arg>`).
    pub fn create_command_arg(&self) -> Option<&str> {
        self.create_command_prefix_and_arg().map(|(_, arg)| arg)
    }

    /// Returns `(completion_path_with_slash, display_name)` 1-level-at-a-time inline candidates
    /// for `/project <arg>` / `/pdf <arg>` (projects only) or `/note <arg>` (projects, PDFs,
    /// and nested notes).
    pub fn create_inline_hint_entries(&self) -> Vec<(String, String)> {
        let Some((prefix, arg)) = self.create_command_prefix_and_arg() else {
            return Vec::new();
        };
        let is_note = prefix == "/note ";

        let (prefix_with_slash, token) = match arg.rfind('/') {
            Some(pos) => (&arg[..=pos], &arg[pos + 1..]),
            None => ("", arg),
        };
        let token_trimmed = token.trim_start();
        let token_lower = token_trimmed.to_ascii_lowercase();
        let slugified_token = slugify(token_trimmed).ok();

        let mut parent_project: Option<String> = None;
        let mut parent_note_rel: Option<String> = None;
        let mut parent_dom_slug: Option<String> = None;

        if !prefix_with_slash.is_empty() {
            for seg in prefix_with_slash.trim_end_matches('/').split('/') {
                let seg_slug = match slugify(seg) {
                    Ok(s) => s,
                    Err(_) => return Vec::new(),
                };
                if parent_dom_slug.is_some() {
                    return Vec::new();
                }
                if parent_note_rel.is_none() {
                    let children = self
                        .repo
                        .list_child_projects(parent_project.as_deref())
                        .unwrap_or_default();
                    if let Some(proj) = children
                        .into_iter()
                        .find(|p| p.slug == seg_slug || p.name.eq_ignore_ascii_case(seg))
                    {
                        parent_project = Some(proj.slug);
                        continue;
                    }
                }
                if !is_note {
                    return Vec::new();
                }
                let Some(ref proj_slug) = parent_project else {
                    return Vec::new();
                };
                let candidate_rel = match parent_note_rel.as_deref() {
                    None => format!("{}/{}.md", crate::config::NOTES_DIR_NAME, seg_slug),
                    Some(parent) => format!(
                        "{}/{}.md",
                        crate::domain::note::note_child_dir_rel(parent),
                        seg_slug
                    ),
                };
                if self.repo.note_path(proj_slug, &candidate_rel).exists() {
                    parent_note_rel = Some(candidate_rel);
                    continue;
                }
                if parent_note_rel.is_none()
                    && let Ok(doms) = self.repo.list_doms(proj_slug)
                    && let Some(dom) = doms
                        .into_iter()
                        .find(|d| d.slug == seg_slug || d.title.eq_ignore_ascii_case(seg))
                {
                    parent_dom_slug = Some(dom.slug);
                    continue;
                }
                return Vec::new();
            }
        }

        // Once inside a PDF (`<project>/<pdf>/`), stop suggesting deeper levels so the user
        // types the note title and presses Enter.
        if parent_dom_slug.is_some() {
            return Vec::new();
        }

        let mut out: Vec<(String, String)> = Vec::new();

        // 1. Child projects (only before descending into a note or PDF).
        if parent_note_rel.is_none()
            && let Ok(children) = self.repo.list_child_projects(parent_project.as_deref())
        {
            for p in children {
                let matches = token_lower.is_empty()
                    || p.slug.starts_with(&token_lower)
                    || slugified_token
                        .as_deref()
                        .is_some_and(|s| p.slug.starts_with(s))
                    || p.name.to_lowercase().starts_with(&token_lower);
                if matches {
                    out.push((format!("{prefix_with_slash}{}/", p.slug), p.name));
                }
            }
        }

        // 2. For `/note`, also list 1-level child notes and PDFs once inside a project.
        if is_note && let Some(ref proj_slug) = parent_project {
            if parent_note_rel.is_none()
                && let Ok(doms) = self.repo.list_doms(proj_slug)
            {
                for d in doms {
                    let matches = token_lower.is_empty()
                        || d.slug.starts_with(&token_lower)
                        || slugified_token
                            .as_deref()
                            .is_some_and(|s| d.slug.starts_with(s))
                        || d.title.to_lowercase().starts_with(&token_lower);
                    if matches {
                        out.push((format!("{prefix_with_slash}{}/", d.slug), d.title));
                    }
                }
            }

            let notes_level: Vec<crate::domain::Note> = if let Ok(all) = self.repo.list_notes(proj_slug)
            {
                match parent_note_rel.as_deref() {
                    None => all,
                    Some(target_rel) => {
                        fn find_children(
                            notes: Vec<crate::domain::Note>,
                            target: &str,
                        ) -> Option<Vec<crate::domain::Note>> {
                            for n in notes {
                                if n.rel_path == target {
                                    return Some(n.children);
                                }
                                if let Some(found) = find_children(n.children, target) {
                                    return Some(found);
                                }
                            }
                            None
                        }
                        find_children(all, target_rel).unwrap_or_default()
                    }
                }
            } else {
                Vec::new()
            };

            for n in notes_level {
                let stem = n
                    .rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&n.rel_path)
                    .strip_suffix(".md")
                    .unwrap_or(&n.rel_path);
                let matches = token_lower.is_empty()
                    || stem.starts_with(&token_lower)
                    || slugified_token
                        .as_deref()
                        .is_some_and(|s| stem.starts_with(s))
                    || n.title.to_lowercase().starts_with(&token_lower);
                if matches {
                    out.push((format!("{prefix_with_slash}{stem}/"), n.title));
                }
            }
        }

        // Prioritize the currently selected project (or PDF when running `/note`).
        match self.selected_entity() {
            Some(EntityRef::Project { slug, .. }) => {
                let preferred = format!("{prefix_with_slash}{slug}/");
                if let Some(pos) = out.iter().position(|(c, _)| c == &preferred) {
                    let item = out.remove(pos);
                    out.insert(0, item);
                }
            }
            Some(EntityRef::Pdf { dom_slug, .. })
            | Some(EntityRef::Dom { slug: dom_slug, .. })
            | Some(EntityRef::Chapter { dom_slug, .. })
                if is_note =>
            {
                let preferred = format!("{prefix_with_slash}{dom_slug}/");
                if let Some(pos) = out.iter().position(|(c, _)| c == &preferred) {
                    let item = out.remove(pos);
                    out.insert(0, item);
                }
            }
            _ => {}
        }
        out
    }

    pub fn create_inline_hint_candidates(&self) -> Vec<String> {
        self.create_inline_hint_entries()
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// Backwards-compatible wrapper for `/project` inline suggestions.
    pub fn project_inline_hint_entries(&self) -> Vec<(String, String)> {
        self.create_inline_hint_entries()
    }

    /// Backwards-compatible wrapper for `/project` inline completion paths.
    pub fn project_inline_hint_candidates(&self) -> Vec<String> {
        self.create_inline_hint_candidates()
    }

    fn handle_command_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.command_input.clear();
                self.command_cursor = 0;
                self.command_hint_idx = None;
                self.history_index = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => {
                if let Some((prefix, _)) = self.create_command_prefix_and_arg() {
                    let candidates = self.create_inline_hint_candidates();
                    if !candidates.is_empty() {
                        let idx = self.command_hint_idx.unwrap_or(0).min(candidates.len() - 1);
                        self.command_input = format!("{prefix}{}", candidates[idx]);
                        self.command_cursor = self.command_input.chars().count();
                        self.command_hint_idx = None;
                        return;
                    }
                    self.command_hint_idx = None;
                }
                if let Some(cmd_name) = autocomplete_candidate(&self.command_input) {
                    self.command_input = if command_takes_args(cmd_name) {
                        format!("/{cmd_name} ")
                    } else {
                        format!("/{cmd_name}")
                    };
                    self.command_cursor = self.command_input.chars().count();
                    self.command_hint_idx = None;
                    return;
                }
                let raw = self.command_input.clone();
                self.command_input.clear();
                self.command_cursor = 0;
                self.command_hint_idx = None;
                self.history_index = None;
                self.mode = Mode::Normal;
                if !raw.trim().is_empty() {
                    self.command_history.push(raw.clone());
                }
                handlers::execute_raw(self, &raw);
            }
            KeyCode::Backspace => {
                if self.command_cursor > 0 {
                    let idx = byte_index_at_char(&self.command_input, self.command_cursor - 1);
                    self.command_input.remove(idx);
                    self.command_cursor -= 1;
                    self.command_hint_idx = None;
                }
            }
            KeyCode::Delete => {
                let len = self.command_input.chars().count();
                if self.command_cursor < len {
                    let idx = byte_index_at_char(&self.command_input, self.command_cursor);
                    self.command_input.remove(idx);
                    self.command_hint_idx = None;
                }
            }
            KeyCode::Left => {
                self.command_cursor = self.command_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let len = self.command_input.chars().count();
                self.command_cursor = (self.command_cursor + 1).min(len);
            }
            KeyCode::Home => {
                self.command_cursor = 0;
            }
            KeyCode::End => {
                self.command_cursor = self.command_input.chars().count();
            }
            KeyCode::Tab => {
                if self.create_command_arg().is_some() {
                    let candidates = self.create_inline_hint_candidates();
                    if !candidates.is_empty() {
                        let cur = self.command_hint_idx.unwrap_or(0);
                        self.command_hint_idx = Some((cur + 1) % candidates.len());
                    }
                    return;
                }
                let suggestions = suggest_commands(&self.command_input);
                if let Some((usage, _)) = suggestions.first() {
                    let cmd_word = usage.split_whitespace().next().unwrap_or("");
                    if !cmd_word.is_empty() {
                        self.command_input = if command_takes_args(cmd_word) {
                            format!("/{cmd_word} ")
                        } else {
                            format!("/{cmd_word}")
                        };
                        self.command_cursor = self.command_input.chars().count();
                        self.command_hint_idx = None;
                    }
                }
            }
            KeyCode::BackTab => {
                if self.create_command_arg().is_some() {
                    let candidates = self.create_inline_hint_candidates();
                    if !candidates.is_empty() {
                        let cur = self.command_hint_idx.unwrap_or(0);
                        self.command_hint_idx =
                            Some((cur + candidates.len() - 1) % candidates.len());
                    }
                }
            }
            KeyCode::Up => {
                if self.command_history.is_empty() {
                    return;
                }
                let next_idx = match self.history_index {
                    None => self.command_history.len() - 1,
                    Some(idx) => idx.saturating_sub(1),
                };
                self.history_index = Some(next_idx);
                self.command_input = self.command_history[next_idx].clone();
                self.command_cursor = self.command_input.chars().count();
                self.command_hint_idx = None;
            }
            KeyCode::Down => {
                let Some(idx) = self.history_index else {
                    return;
                };
                if idx + 1 < self.command_history.len() {
                    self.history_index = Some(idx + 1);
                    self.command_input = self.command_history[idx + 1].clone();
                } else {
                    self.history_index = None;
                    self.command_input.clear();
                }
                self.command_cursor = self.command_input.chars().count();
                self.command_hint_idx = None;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let idx = byte_index_at_char(&self.command_input, self.command_cursor);
                self.command_input.insert(idx, c);
                self.command_cursor += 1;
                self.command_hint_idx = None;
            }
            _ => {}
        }
    }

    /// Returns `true` when a PDF is currently open in the right panel.
    pub fn has_open_pdf(&self) -> bool {
        matches!(self.right_panel, RightPanelView::OpenDom { .. })
    }

    /// Returns `true` when the left panel is showing a rendered Markdown note (`Live Note`).
    pub fn is_note_in_left_panel(&self) -> bool {
        matches!(self.left_panel, LeftPanelView::Note) && self.live_note.is_some()
    }

    /// Returns `true` when Focus Mode is active (retained for compatibility: true when a PDF
    /// is open AND the rendered note is active in the left panel).
    pub fn is_focus_mode(&self) -> bool {
        self.has_open_pdf() && self.is_note_in_left_panel()
    }

    /// Returns `true` when PDF annotate (`INSERT`) mode is currently active.
    pub fn is_pdf_annotating(&self) -> bool {
        self.has_open_pdf() && self.pdf_viewer.as_ref().is_some_and(|v| v.annotate.active)
    }

    /// Exits PDF annotate (`INSERT`) mode back to read-only PDF view while staying in Focus Mode.
    /// When `discard` is `true`, drops staged `pending_annotations` and clears `dirty`.
    pub fn exit_pdf_annotate_mode(&mut self, discard: bool) {
        if let Some(viewer) = self.pdf_viewer.as_mut() {
            viewer.annotate.active = false;
            viewer.annotate.visual_anchor = None;
            if discard {
                viewer.pending_annotations = None;
                viewer.dirty = false;
                viewer.invalidate_protocol_cache();
            }
            if viewer.display_mode == PdfDisplayMode::Image {
                viewer.current_bboxes = None;
            }
        }
        self.focus = Focus::RightPanel;
        self.reload_pdf_page_image();
        self.set_status(StatusLevel::Info, "Exited PDF annotate mode (read-only)");
    }

    /// Returns `true` when editing a chapter or standalone note inside the left column
    /// while keeping the PDF viewer open on the right in Focus Mode.
    pub fn is_editing_in_focus_mode(&self) -> bool {
        self.is_focus_mode()
            && matches!(
                self.active_editor,
                Some(RightEditor::Chapter(_) | RightEditor::Note(_))
            )
    }

    /// Returns the open PDF's chapter notes (fuzzy-filtered and ranked by `floating_query`
    /// when non-empty) for the floating Browser window in Focus Mode.
    pub fn floating_pdf_chapter_nodes(&self) -> (String, Vec<BrowserNode>) {
        let RightPanelView::OpenDom {
            project_slug,
            dom_slug,
        } = &self.right_panel
        else {
            return (String::new(), Vec::new());
        };
        let Ok(dom) = self.repo.load_dom(project_slug, dom_slug) else {
            return (dom_slug.clone(), Vec::new());
        };
        let query = self.floating_query.trim();
        if query.is_empty() {
            let nodes = order_chapters_preorder(&dom.chapters)
                .into_iter()
                .map(|(rel_path, depth, has_children)| {
                    let file = rel_path.rsplit('/').next().unwrap_or(&rel_path);
                    let display_name = file.strip_suffix(".md").unwrap_or(file).to_owned();
                    BrowserNode {
                        depth,
                        expandable: has_children,
                        expanded: has_children,
                        entity: EntityRef::Chapter {
                            project_slug: project_slug.clone(),
                            dom_slug: dom_slug.clone(),
                            rel_path,
                            display_name,
                        },
                    }
                })
                .collect();
            return (dom.title, nodes);
        }

        let has_children_map: std::collections::HashMap<String, bool> =
            order_chapters_preorder(&dom.chapters)
            .into_iter()
            .map(|(rel, _, has)| (rel, has))
            .collect();
        let mut scored: Vec<(usize, BrowserNode)> = dom
            .chapters
            .into_iter()
            .filter_map(|rel_path| {
                let file = rel_path.rsplit('/').next().unwrap_or(&rel_path);
                let display_name = file.strip_suffix(".md").unwrap_or(file).to_owned();
                let score = fuzzy_score(query, &display_name, &dom.title)?;
                let has_children = has_children_map.get(&rel_path).copied().unwrap_or(false);
                Some((
                    score,
                    BrowserNode {
                        depth: 0,
                        expandable: has_children,
                        expanded: false,
                        entity: EntityRef::Chapter {
                            project_slug: project_slug.clone(),
                            dom_slug: dom_slug.clone(),
                            rel_path,
                            display_name,
                        },
                    },
                ))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.entity.display_name().cmp(b.1.entity.display_name()))
        });
        let nodes = scored.into_iter().map(|(_, n)| n).collect();
        (dom.title, nodes)
    }

    /// Opens the floating same-PDF note fuzzy finder popup when focused on a PDF-linked note.
    pub fn open_floating_browser(&mut self) {
        if !self.has_open_pdf() && !self.is_note_in_left_panel() {
            return;
        }
        self.floating_query.clear();
        self.floating_target = match self.focus {
            Focus::LiveNote => Focus::LiveNote,
            _ => Focus::RightPanel,
        };
        let (_, nodes) = self.floating_pdf_chapter_nodes();
        if let Some(active_rel) = self.live_note.as_ref().map(|n| n.rel_path.as_str())
            && let Some(idx) = nodes.iter().position(|n| {
                matches!(&n.entity, EntityRef::Chapter { rel_path, .. } if rel_path == active_rel)
            })
        {
            self.floating_cursor = idx;
        } else {
            self.floating_cursor = 0;
        }
        self.pending_g = false;
        self.pending_f = false;
        self.count_buffer.clear();
        self.show_floating_browser = true;
        self.focus = Focus::Browser;
    }

    fn handle_floating_browser_key(&mut self, key: KeyEvent) {
        let (_, nodes) = self.floating_pdf_chapter_nodes();
        match key.code {
            KeyCode::Down | KeyCode::Tab => {
                if !nodes.is_empty() {
                    let cur = self.floating_cursor.min(nodes.len() - 1);
                    self.floating_cursor = (cur + 1) % nodes.len();
                }
            }
            KeyCode::Up | KeyCode::BackTab => {
                if !nodes.is_empty() {
                    let cur = self.floating_cursor.min(nodes.len() - 1);
                    self.floating_cursor = (cur + nodes.len() - 1) % nodes.len();
                }
            }
            KeyCode::Backspace => {
                self.floating_query.pop();
                self.floating_cursor = 0;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.floating_query.push(c);
                self.floating_cursor = 0;
            }
            KeyCode::Enter => {
                let target = self.floating_target;
                let idx = self.floating_cursor.min(nodes.len().saturating_sub(1));
                if let Some(node) = nodes.get(idx)
                    && let EntityRef::Chapter {
                        project_slug,
                        dom_slug,
                        rel_path,
                        display_name,
                    } = node.entity.clone()
                {
                    if target == Focus::LiveNote {
                        // Opened from left column (`Live Note`): switch only the note,
                        // leaving the right-panel PDF page unchanged.
                        self.record_current_chapter_save_point();
                        if let Ok(ch_content) =
                            self.repo.load_chapter(&project_slug, &dom_slug, &rel_path)
                        {
                            let mut note_ed = ChapterEditor::new(
                                project_slug.clone(),
                                dom_slug.clone(),
                                rel_path.clone(),
                                &ch_content,
                            );
                            if let Ok(dom) = self.repo.load_dom(&project_slug, &dom_slug)
                                && let Some(sp) = dom.save_point(&rel_path)
                            {
                                note_ed.row =
                                    sp.note_row.min(note_ed.lines.len().saturating_sub(1));
                            }
                            self.live_note = Some(note_ed);
                        }
                        self.last_opened_chapter =
                            Some((project_slug.clone(), dom_slug.clone(), rel_path.clone()));
                        self.select_chapter(&project_slug, &dom_slug, &rel_path);
                    } else {
                        self.open_chapter_in_pdf(
                            &project_slug,
                            &dom_slug,
                            &rel_path,
                            &display_name,
                        );
                        self.select_chapter(&project_slug, &dom_slug, &rel_path);
                    }
                }
                self.floating_query.clear();
                self.show_floating_browser = false;
                self.focus = target;
            }
            KeyCode::Esc => {
                let target = self.floating_target;
                self.floating_query.clear();
                self.show_floating_browser = false;
                self.focus = target;
            }
            _ => {}
        }
    }

    fn handle_live_note_key(&mut self, key: KeyEvent) {
        let Some(mut ch) = self.live_note.take() else {
            return;
        };

        // Live Note during /open is strictly read-only: j/k (and Up/Down) movement,
        // `ff` opens the floating chapter Browser, `Tab` switches to PDF, `q` exits Focus Mode.
        match key.code {
            KeyCode::Char('/') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                self.command_input = "/".to_owned();
                self.command_cursor = 1;
                self.history_index = None;
                self.mode = Mode::Command;
            }
            KeyCode::Char(':') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                self.command_input = ":".to_owned();
                self.command_cursor = 1;
                self.history_index = None;
                self.mode = Mode::Command;
            }
            KeyCode::Char('f') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                if self.pending_f {
                    self.pending_f = false;
                    self.live_note = Some(ch);
                    self.open_fuzzy_finder();
                    return;
                } else {
                    self.pending_f = true;
                }
            }
            KeyCode::Tab => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                if self.has_right_panel() {
                    self.focus = Focus::RightPanel;
                }
            }
            KeyCode::Char(d) if d.is_ascii_digit() => {
                self.pending_f = false;
                if d != '0' || !ch.count_buffer.is_empty() {
                    ch.count_buffer.push(d);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.pending_f = false;
                let n = ch.take_count();
                ch.move_down(n);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.pending_f = false;
                let n = ch.take_count();
                ch.move_up(n);
            }
            KeyCode::Char('n') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                self.live_note = Some(ch);
                self.step_focus_search_match(true);
                return;
            }
            KeyCode::Char('N') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                self.live_note = Some(ch);
                self.step_focus_search_match(false);
                return;
            }
            KeyCode::Char('q') => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                self.live_note = Some(ch);
                self.close_left_note_panel();
                return;
            }
            KeyCode::Esc => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
                if self.update_notice.is_some() && !self.update_notice_dismissed {
                    self.update_notice_dismissed = true;
                } else {
                    self.live_note = Some(ch);
                    self.close_left_note_panel();
                    return;
                }
            }
            _ => {
                ch.pending_g = false;
                ch.pending_d = false;
                ch.count_buffer.clear();
                self.pending_f = false;
            }
        }

        self.live_note = Some(ch);
    }

    fn handle_right_editor_key(&mut self, key: KeyEvent) {
        // Tab from non-form editors cycles focus; `/` enters Command mode when not inserting.
        let is_inserting_chapter = matches!(
            self.active_editor,
            Some(RightEditor::Chapter(ref ch)) | Some(RightEditor::Note(ref ch)) if ch.insert_mode
        );

        match &mut self.active_editor {
            Some(RightEditor::Project(proj)) => match key.code {
                KeyCode::Tab => {
                    if proj.active_field == 2 {
                        self.focus = self.focus.next();
                    } else {
                        proj.next_field();
                    }
                }
                KeyCode::Down => proj.next_field(),
                KeyCode::Up => proj.prev_field(),
                KeyCode::Backspace => {
                    proj.active_field_mut().pop();
                    proj.dirty = true;
                }
                KeyCode::Char('/') if proj.active_field == 0 && proj.name.is_empty() => {
                    self.command_input = "/".to_owned();
                    self.command_cursor = 1;
                    self.history_index = None;
                    self.mode = Mode::Command;
                }
                KeyCode::Char(':') if proj.active_field == 0 && proj.name.is_empty() => {
                    self.command_input = ":".to_owned();
                    self.command_cursor = 1;
                    self.history_index = None;
                    self.mode = Mode::Command;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    proj.active_field_mut().push(c);
                    proj.dirty = true;
                }
                KeyCode::Esc => self.focus = Focus::Browser,
                _ => {}
            },
            Some(RightEditor::Dom(dom)) => match key.code {
                KeyCode::Tab => dom.editing_title = !dom.editing_title,
                KeyCode::Esc => self.focus = Focus::Browser,
                KeyCode::Char('/') if !dom.editing_title => {
                    self.command_input = "/".to_owned();
                    self.command_cursor = 1;
                    self.history_index = None;
                    self.mode = Mode::Command;
                }
                KeyCode::Char(':') if !dom.editing_title => {
                    self.command_input = ":".to_owned();
                    self.command_cursor = 1;
                    self.history_index = None;
                    self.mode = Mode::Command;
                }
                KeyCode::Char('j') | KeyCode::Down if !dom.editing_title => {
                    if dom.selected_chapter + 1 < dom.chapters.len() {
                        dom.selected_chapter += 1;
                    }
                }
                KeyCode::Char('k') | KeyCode::Up if !dom.editing_title => {
                    dom.selected_chapter = dom.selected_chapter.saturating_sub(1);
                }
                KeyCode::Char('J') if !dom.editing_title => dom.move_chapter_down(),
                KeyCode::Char('K') if !dom.editing_title => dom.move_chapter_up(),
                KeyCode::Enter if !dom.editing_title => {
                    if let Some(rel) = dom.chapters.get(dom.selected_chapter).cloned() {
                        let p = dom.project_slug.clone();
                        let d = dom.original_slug.clone();
                        self.select_chapter(&p, &d, &rel);
                        self.edit_selected_entity();
                    }
                }
                KeyCode::Backspace if dom.editing_title => {
                    dom.title.pop();
                    dom.dirty = true;
                }
                KeyCode::Char(c)
                    if dom.editing_title && !key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    dom.title.push(c);
                    dom.dirty = true;
                }
                _ => {}
            },
            Some(RightEditor::Chapter(ch)) | Some(RightEditor::Note(ch)) => {
                if ch.search_input.is_some() {
                    match key.code {
                        KeyCode::Esc => {
                            ch.search_input = None;
                        }
                        KeyCode::Enter => {
                            if let Some((query, forward)) = ch.search_input.take() {
                                ch.search_query = query;
                                ch.search_forward = forward;
                                ch.find_next_match(forward);
                            }
                        }
                        KeyCode::Backspace => {
                            if let Some((ref mut q, _)) = ch.search_input {
                                q.pop();
                            }
                        }
                        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                            if let Some((ref mut q, _)) = ch.search_input {
                                q.push(c);
                            }
                        }
                        _ => {}
                    }
                    return;
                }

                if is_inserting_chapter {
                    match key.code {
                        KeyCode::Esc => ch.insert_mode = false,
                        KeyCode::Enter => ch.insert_newline(),
                        KeyCode::Backspace => ch.backspace(),
                        KeyCode::Left => ch.move_left(),
                        KeyCode::Right => ch.move_right(),
                        KeyCode::Up => ch.move_up(1),
                        KeyCode::Down => ch.move_down(1),
                        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                            ch.insert_char(c);
                        }
                        _ => {}
                    }
                    return;
                }

                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('q'))
                {
                    ch.pending_g = false;
                    ch.count_buffer.clear();
                    if matches!(
                        ch.visual.as_ref().map(|v| v.kind),
                        Some(EditorVisualKind::Block)
                    ) {
                        ch.exit_visual();
                    } else {
                        ch.enter_visual(EditorVisualKind::Block);
                    }
                    return;
                }

                if ch.visual.is_some() {
                    match key.code {
                        KeyCode::Esc => ch.exit_visual(),
                        KeyCode::Char('v') => {
                            if matches!(
                                ch.visual.as_ref().map(|v| v.kind),
                                Some(EditorVisualKind::Char)
                            ) {
                                ch.exit_visual();
                            } else {
                                ch.enter_visual(EditorVisualKind::Char);
                            }
                        }
                        KeyCode::Char('o') => ch.swap_visual_anchor(),
                        KeyCode::Char('y') => {
                            ch.yank_visual();
                        }
                        KeyCode::Char('d') | KeyCode::Char('x') => {
                            ch.delete_visual();
                        }
                        KeyCode::Char(d) if d.is_ascii_digit() => {
                            if d != '0' || !ch.count_buffer.is_empty() {
                                ch.count_buffer.push(d);
                                ch.pending_g = false;
                            } else {
                                ch.move_line_start();
                            }
                        }
                        KeyCode::Char('j') | KeyCode::Down => {
                            ch.pending_g = false;
                            let n = ch.take_count();
                            ch.move_down(n);
                        }
                        KeyCode::Char('k') | KeyCode::Up => {
                            ch.pending_g = false;
                            let n = ch.take_count();
                            ch.move_up(n);
                        }
                        KeyCode::Char('h') | KeyCode::Left => ch.move_left(),
                        KeyCode::Char('l') | KeyCode::Right => ch.move_right(),
                        KeyCode::Char('w') => {
                            ch.pending_g = false;
                            let n = ch.take_count();
                            ch.move_word_forward(n);
                        }
                        KeyCode::Char('f') => ch.start_search(true),
                    KeyCode::Char('F') => ch.start_search(false),
                    KeyCode::Char('n') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        if !ch.search_query.is_empty() {
                            ch.find_next_match(ch.search_forward);
                        }
                    }
                    KeyCode::Char('N') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        if !ch.search_query.is_empty() {
                            ch.find_next_match(!ch.search_forward);
                        }
                    }
                    KeyCode::Char('b') => {
                            ch.pending_g = false;
                            let n = ch.take_count();
                            ch.move_word_backward(n);
                        }
                        KeyCode::Char('$') => ch.move_line_end(),
                        KeyCode::Char('g') => {
                            if ch.pending_g {
                                ch.pending_g = false;
                                ch.count_buffer.clear();
                                ch.jump_top();
                            } else {
                                ch.pending_g = true;
                            }
                        }
                        KeyCode::Char('G') => {
                            ch.pending_g = false;
                            if ch.count_buffer.is_empty() {
                                ch.jump_bottom();
                            } else {
                                let line = ch.take_count();
                                ch.jump_to_line(line);
                            }
                        }
                        _ => {
                            ch.pending_g = false;
                        }
                    }
                    return;
                }

                match key.code {
                    KeyCode::Char('/') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        ch.count_buffer.clear();
                        self.fuzzy_input.clear();
                        self.fuzzy_cursor = 0;
                        self.fuzzy_selected = 0;
                        self.global_search_only = true;
                        self.mode = Mode::FuzzySearch;
                    }
                    KeyCode::Char(':') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        ch.count_buffer.clear();
                        self.command_input = ":".to_owned();
                        self.command_cursor = 1;
                        self.history_index = None;
                        self.mode = Mode::Command;
                    }
                    KeyCode::Tab => {
                        ch.pending_d = false;
                        if !self.is_focus_mode() {
                            self.focus = self.focus.next();
                        }
                    }
                    KeyCode::Char('v') => {
                        ch.pending_d = false;
                        ch.enter_visual(EditorVisualKind::Char);
                    }
                    KeyCode::Char('p') => {
                        ch.pending_d = false;
                        ch.paste_register(false);
                    }
                    KeyCode::Char('P') => {
                        ch.pending_d = false;
                        ch.paste_register(true);
                    }
                    KeyCode::Char('i') => {
                        ch.pending_d = false;
                        ch.insert_mode = true;
                    }
                    KeyCode::Char('a') => {
                        ch.pending_d = false;
                        ch.move_right();
                        ch.insert_mode = true;
                    }
                    KeyCode::Char('o') => {
                        ch.pending_d = false;
                        ch.open_line_below();
                    }
                    KeyCode::Char('O') => {
                        ch.pending_d = false;
                        ch.open_line_above();
                    }
                    KeyCode::Char('d') => {
                        ch.pending_g = false;
                        if ch.pending_d {
                            ch.pending_d = false;
                            let n = ch.take_count();
                            ch.delete_lines(n);
                        } else {
                            ch.pending_d = true;
                        }
                    }
                    KeyCode::Char('D') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        ch.count_buffer.clear();
                        ch.delete_to_line_end();
                    }
                    KeyCode::Char('x') => {
                        ch.pending_d = false;
                        ch.delete_char();
                    }
                    KeyCode::Char(d) if d.is_ascii_digit() => {
                        if d != '0' || !ch.count_buffer.is_empty() {
                            ch.count_buffer.push(d);
                            ch.pending_g = false;
                        } else {
                            ch.pending_d = false;
                            ch.col = 0;
                        }
                    }
                    KeyCode::Char('j') | KeyCode::Down => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        let n = ch.take_count();
                        ch.move_down(n);
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        let n = ch.take_count();
                        ch.move_up(n);
                    }
                    KeyCode::Char('h') | KeyCode::Left => {
                        ch.pending_d = false;
                        ch.move_left();
                    }
                    KeyCode::Char('l') | KeyCode::Right => {
                        ch.pending_d = false;
                        ch.move_right();
                    }
                    KeyCode::Char('w') => {
                        ch.pending_g = false;
                        let n = ch.take_count();
                        if ch.pending_d {
                            ch.pending_d = false;
                            ch.delete_word_forward(n);
                        } else {
                            ch.move_word_forward(n);
                        }
                    }
                    KeyCode::Char('f') => ch.start_search(true),
                    KeyCode::Char('F') => ch.start_search(false),
                    KeyCode::Char('n') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        if !ch.search_query.is_empty() {
                            ch.find_next_match(ch.search_forward);
                        }
                    }
                    KeyCode::Char('N') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        if !ch.search_query.is_empty() {
                            ch.find_next_match(!ch.search_forward);
                        }
                    }
                    KeyCode::Char('b') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        let n = ch.take_count();
                        ch.move_word_backward(n);
                    }
                    KeyCode::Char('$') => {
                        ch.pending_d = false;
                        ch.col = ch.current_line_len().saturating_sub(1);
                    }
                    KeyCode::Char('g') => {
                        ch.pending_d = false;
                        if ch.pending_g {
                            ch.pending_g = false;
                            ch.count_buffer.clear();
                            ch.jump_top();
                        } else {
                            ch.pending_g = true;
                        }
                    }
                    KeyCode::Char('G') => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        if ch.count_buffer.is_empty() {
                            ch.jump_bottom();
                        } else {
                            let line = ch.take_count();
                            ch.jump_to_line(line);
                        }
                    }
                    KeyCode::Enter => {
                        ch.pending_d = false;
                        if !ch.dom_slug.is_empty() {
                            let line = ch.lines.get(ch.row).cloned().unwrap_or_default();
                            let p = ch.project_slug.clone();
                            let d = ch.dom_slug.clone();
                            let ul_id = ch
                                .underline_id_at_cursor()
                                .or_else(|| self.find_underline_id_for_line(&p, &d, &line));
                            if let Some(id) = ul_id {
                                self.jump_to_underline(&p, &d, &id);
                            }
                        }
                    }
                    KeyCode::Esc => {
                        ch.pending_g = false;
                        ch.pending_d = false;
                        ch.count_buffer.clear();
                        ch.clear_search();
                    }
                    _ => {}
                }
            }
            None => {}
        }
    }

    fn handle_pdf_annotate_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.pending_g = false;
                self.pending_f = false;
                self.pending_d = false;
                self.count_buffer.clear();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && viewer.annotate.visual_anchor.is_some()
                {
                    viewer.annotate.visual_anchor = None;
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Tab => true,
            KeyCode::Char('g') => {
                if self.pending_g {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    if let Some(viewer) = self.pdf_viewer.as_mut()
                        && let Some(page) = viewer.current_bboxes.as_ref()
                    {
                        viewer.annotate.jump_top(page);
                    }
                    self.reload_pdf_page_image();
                } else {
                    self.pending_g = true;
                }
                true
            }
            KeyCode::Char('G') => {
                self.pending_g = false;
                let has_count = !self.count_buffer.is_empty();
                let line = if has_count { self.take_count() } else { 0 };
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    if has_count {
                        viewer.annotate.jump_to_line(page, line);
                    } else {
                        viewer.annotate.jump_bottom(page);
                    }
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('$') => {
                self.pending_g = false;
                self.count_buffer.clear();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    viewer.annotate.move_line_end(page);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('h') | KeyCode::Left => {
                self.pending_g = false;
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    viewer.annotate.move_word_left(page);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Char('w') => {
                self.pending_g = false;
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    for _ in 0..count {
                        viewer.annotate.move_word_right(page);
                    }
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('b') => {
                self.pending_g = false;
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    for _ in 0..count {
                        viewer.annotate.move_word_left(page);
                    }
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.pending_g = false;
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    viewer.annotate.move_line_down(page, count);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.pending_g = false;
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.current_bboxes.as_ref()
                {
                    viewer.annotate.move_line_up(page, count);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('v') => {
                self.pending_g = false;
                if let Some(viewer) = self.pdf_viewer.as_mut() {
                    viewer.annotate.toggle_visual();
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('x')
                if self
                    .pdf_viewer
                    .as_ref()
                    .is_some_and(|v| v.annotate.visual_anchor.is_some()) =>
            {
                self.remove_underlines_in_selection();
                true
            }
            KeyCode::Char('u') => {
                self.pending_g = false;
                self.underline_selection();
                true
            }
            KeyCode::Char('c') => {
                self.pending_g = false;
                self.cite_active_underline_to_chapter();
                true
            }
            KeyCode::Char('q') => true,
            _ => false,
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => self.execute_confirmed_delete(),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.pending_delete = None;
                self.mode = Mode::Normal;
                self.set_status(StatusLevel::Info, "Delete cancelled");
            }
            _ => {}
        }
    }

    fn handle_confirm_paste_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('s') | KeyCode::Char('S') => {
                let Some(pending) = self.pending_paste.take() else {
                    self.mode = Mode::Normal;
                    return;
                };
                self.mode = Mode::Normal;
                self.execute_browser_paste(pending.items, pending.target, PastePlacement::SameLevel);
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                let Some(pending) = self.pending_paste.take() else {
                    self.mode = Mode::Normal;
                    return;
                };
                self.mode = Mode::Normal;
                self.execute_browser_paste(pending.items, pending.target, PastePlacement::Nested);
            }
            KeyCode::Esc => {
                self.pending_paste = None;
                self.mode = Mode::Normal;
                self.set_status(StatusLevel::Info, "Paste cancelled");
            }
            _ => {}
        }
    }

    fn parent_note_rel(rel_path: &str) -> Option<String> {
        let (dir, _) = rel_path.rsplit_once('/')?;
        if dir == crate::config::NOTES_DIR_NAME {
            None
        } else {
            Some(format!("{dir}.md"))
        }
    }

    fn entity_project_slug(entity: &EntityRef) -> &str {
        match entity {
            EntityRef::Project { slug, .. } => slug,
            EntityRef::Note { project_slug, .. }
            | EntityRef::Dom { project_slug, .. }
            | EntityRef::Pdf { project_slug, .. }
            | EntityRef::Chapter { project_slug, .. } => project_slug,
        }
    }

    fn entity_label(entity: &EntityRef) -> &str {
        match entity {
            EntityRef::Project { name, .. } => name,
            EntityRef::Note { display_name, .. } => display_name,
            EntityRef::Dom { title, .. } => title,
            EntityRef::Pdf { filename, .. } => filename,
            EntityRef::Chapter { display_name, .. } => display_name,
        }
    }

    fn project_is_ancestor_of(
        ancestor_slug: &str,
        candidate_slug: &str,
        all_projects: &[crate::domain::Project],
    ) -> bool {
        let mut cur = all_projects
            .iter()
            .find(|p| p.slug == candidate_slug)
            .and_then(|p| p.parent.as_deref());
        let mut hops = 0;
        while let Some(parent) = cur {
            if parent == ancestor_slug {
                return true;
            }
            hops += 1;
            if hops > all_projects.len() {
                break;
            }
            cur = all_projects
                .iter()
                .find(|p| p.slug == parent)
                .and_then(|p| p.parent.as_deref());
        }
        false
    }

    fn entity_is_descendant_of(
        candidate: &EntityRef,
        ancestor: &EntityRef,
        all_projects: &[crate::domain::Project],
    ) -> bool {
        if candidate == ancestor {
            return false;
        }
        match ancestor {
            EntityRef::Project { slug: anc_slug, .. } => match candidate {
                EntityRef::Project { slug, .. } => {
                    Self::project_is_ancestor_of(anc_slug, slug, all_projects)
                }
                _ => {
                    let proj = Self::entity_project_slug(candidate);
                    proj == anc_slug || Self::project_is_ancestor_of(anc_slug, proj, all_projects)
                }
            },
            EntityRef::Note {
                project_slug: ap,
                rel_path: ar,
                ..
            } => matches!(
                candidate,
                EntityRef::Note { project_slug: cp, rel_path: cr, .. }
                    if cp == ap
                        && cr.starts_with(&format!("{}/", crate::domain::note_child_dir_rel(ar)))
            ),
            EntityRef::Dom {
                project_slug: ap,
                slug: ad,
                ..
            }
            | EntityRef::Pdf {
                project_slug: ap,
                dom_slug: ad,
                ..
            } => matches!(
                candidate,
                EntityRef::Chapter { project_slug: cp, dom_slug: cd, .. }
                    if cp == ap && cd == ad
            ),
            EntityRef::Chapter {
                project_slug: ap,
                dom_slug: ad,
                rel_path: ar,
                ..
            } => matches!(
                candidate,
                EntityRef::Chapter { project_slug: cp, dom_slug: cd, rel_path: cr, .. }
                    if cp == ap
                        && cd == ad
                        && cr.starts_with(&format!(
                            "{}/",
                            crate::domain::chapter::chapter_child_dir_rel(ar)
                        ))
            ),
        }
    }

    fn deduplicate_yanked_entities(&self, raw: Vec<EntityRef>) -> Vec<EntityRef> {
        let all_projects = self.repo.list_projects().unwrap_or_default();
        let mut unique = Vec::new();
        for item in raw {
            if !unique.contains(&item) {
                unique.push(item);
            }
        }
        let snapshot = unique.clone();
        unique
            .into_iter()
            .filter(|cand| {
                !snapshot
                    .iter()
                    .any(|anc| Self::entity_is_descendant_of(cand, anc, &all_projects))
            })
            .collect()
    }

    fn yank_browser_entities(&mut self, entities: Vec<EntityRef>) {
        let deduped = self.deduplicate_yanked_entities(entities);
        if deduped.is_empty() {
            return;
        }
        let msg = if deduped.len() == 1 {
            let item = &deduped[0];
            let kind = match item {
                EntityRef::Project { .. } => "project",
                EntityRef::Note { .. } => "note",
                EntityRef::Dom { .. } | EntityRef::Pdf { .. } => "PDF",
                EntityRef::Chapter { .. } => "chapter",
            };
            format!("Yanked {kind} '{}'", Self::entity_label(item))
        } else {
            format!("Yanked {} item(s)", deduped.len())
        };
        self.browser_clipboard = deduped;
        self.set_status(StatusLevel::Info, msg);
    }

    fn needs_paste_placement_prompt(items: &[EntityRef], target: &EntityRef) -> bool {
        match target {
            EntityRef::Note { .. } | EntityRef::Chapter { .. } => items
                .iter()
                .any(|e| matches!(e, EntityRef::Note { .. } | EntityRef::Chapter { .. })),
            EntityRef::Project { .. } => items
                .iter()
                .any(|e| matches!(e, EntityRef::Project { .. })),
            EntityRef::Dom { .. } | EntityRef::Pdf { .. } => false,
        }
    }

    fn request_browser_paste(&mut self) {
        if self.browser_clipboard.is_empty() {
            self.set_status(StatusLevel::Info, "Clipboard is empty");
            return;
        }
        let items = self.browser_clipboard.clone();
        let Some(target) = self.selected_entity() else {
            // Empty browser: allow pasting projects at root.
            if items.iter().all(|e| matches!(e, EntityRef::Project { .. })) {
                self.paste_root_projects(items);
            } else {
                self.set_status(
                    StatusLevel::Error,
                    "Select a target project, PDF, or note to paste into",
                );
            }
            return;
        };

        if Self::needs_paste_placement_prompt(&items, &target) {
            let label = Self::entity_label(&target);
            let prompt = if items.len() == 1 {
                format!(
                    "Paste '{}' at '{label}': [s] same-level  [n] nested  [Esc] cancel",
                    Self::entity_label(&items[0])
                )
            } else {
                format!(
                    "Paste {} item(s) at '{label}': [s] same-level  [n] nested  [Esc] cancel",
                    items.len()
                )
            };
            self.pending_paste = Some(PendingPaste {
                items,
                target,
                prompt,
            });
            self.mode = Mode::ConfirmPaste;
        } else {
            self.execute_browser_paste(items, target, PastePlacement::Nested);
        }
    }

    fn paste_root_projects(&mut self, items: Vec<EntityRef>) {
        let mut pasted = 0usize;
        let mut first_slug: Option<String> = None;
        let mut last_err: Option<String> = None;
        for item in items {
            if let EntityRef::Project { slug, .. } = item {
                match self.repo.copy_project(&slug, None) {
                    Ok(proj) => {
                        pasted += 1;
                        if first_slug.is_none() {
                            first_slug = Some(proj.slug);
                        }
                    }
                    Err(err) => last_err = Some(err.to_string()),
                }
            }
        }
        if pasted > 0 {
            if let Err(err) = self.reload_tree() {
                self.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                return;
            }
            if let Some(slug) = first_slug {
                self.select_project(&slug);
            }
            self.trigger_auto_sync();
            let msg = match last_err {
                Some(err) => format!("Pasted {pasted} project(s) (with error: {err})"),
                None => format!("Pasted {pasted} project(s)"),
            };
            self.set_status(StatusLevel::Info, msg);
        } else if let Some(err) = last_err {
            self.set_status(StatusLevel::Error, err);
        }
    }

    fn execute_browser_paste(
        &mut self,
        items: Vec<EntityRef>,
        target: EntityRef,
        placement: PastePlacement,
    ) {
        let target_proj = Self::entity_project_slug(&target).to_owned();
        let mut pasted = 0usize;
        let mut first_pasted: Option<EntityRef> = None;
        let mut errors: Vec<String> = Vec::new();

        for item in items {
            match item {
                EntityRef::Pdf {
                    project_slug: sp,
                    dom_slug: sd,
                    ..
                }
                | EntityRef::Dom {
                    project_slug: sp,
                    slug: sd,
                    ..
                } => match self.repo.copy_dom(&sp, &sd, &target_proj) {
                    Ok(dom) => {
                        pasted += 1;
                        self.expand_project_ancestors(&target_proj);
                        self.expand_project(&target_proj);
                        if first_pasted.is_none() {
                            first_pasted = Some(EntityRef::Pdf {
                                project_slug: target_proj.clone(),
                                dom_slug: dom.slug,
                                filename: dom.title,
                            });
                        }
                    }
                    Err(err) => errors.push(err.to_string()),
                },
                EntityRef::Project { slug: sp, .. } => {
                    let parent_slug = match (&target, placement) {
                        (EntityRef::Project { slug: tp, .. }, PastePlacement::SameLevel) => {
                            self.repo.load_project(tp).ok().and_then(|p| p.parent)
                        }
                        _ => Some(target_proj.clone()),
                    };
                    match self.repo.copy_project(&sp, parent_slug.as_deref()) {
                        Ok(proj) => {
                            pasted += 1;
                            if let Some(ref p) = parent_slug {
                                self.expand_project_ancestors(p);
                                self.expand_project(p);
                            }
                            if first_pasted.is_none() {
                                first_pasted = Some(EntityRef::Project {
                                    slug: proj.slug,
                                    name: proj.name,
                                });
                            }
                        }
                        Err(err) => errors.push(err.to_string()),
                    }
                }
                EntityRef::Note {
                    project_slug: sp,
                    rel_path: sr,
                    ..
                } => match &target {
                    EntityRef::Project { slug: tp, .. } => {
                        match self.repo.copy_note(&sp, &sr, tp, None) {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Note {
                                        project_slug: tp.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                    EntityRef::Note {
                        project_slug: tp,
                        rel_path: tr,
                        ..
                    } => {
                        let parent_rel = match placement {
                            PastePlacement::Nested => Some(tr.clone()),
                            PastePlacement::SameLevel => Self::parent_note_rel(tr),
                        };
                        match self
                            .repo
                            .copy_note(&sp, &sr, tp, parent_rel.as_deref())
                        {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                if let Some(ref p) = parent_rel {
                                    self.expanded_notes.insert((tp.clone(), p.clone()));
                                }
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Note {
                                        project_slug: tp.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                    EntityRef::Dom {
                        project_slug: tp,
                        slug: td,
                        ..
                    }
                    | EntityRef::Pdf {
                        project_slug: tp,
                        dom_slug: td,
                        ..
                    } => match self.repo.copy_note_to_chapter(&sp, &sr, tp, td, None) {
                        Ok(new_rel) => {
                            pasted += 1;
                            self.expand_project_ancestors(tp);
                            self.expand_project(tp);
                            self.expand_dom(tp, td);
                            if first_pasted.is_none() {
                                first_pasted = Some(EntityRef::Chapter {
                                    project_slug: tp.clone(),
                                    dom_slug: td.clone(),
                                    display_name: new_rel.clone(),
                                    rel_path: new_rel,
                                });
                            }
                        }
                        Err(err) => errors.push(err.to_string()),
                    },
                    EntityRef::Chapter {
                        project_slug: tp,
                        dom_slug: td,
                        rel_path: tr,
                        ..
                    } => {
                        let parent_rel = match placement {
                            PastePlacement::Nested => Some(tr.clone()),
                            PastePlacement::SameLevel => {
                                crate::domain::chapter::parent_chapter_rel(tr)
                            }
                        };
                        match self.repo.copy_note_to_chapter(
                            &sp,
                            &sr,
                            tp,
                            td,
                            parent_rel.as_deref(),
                        ) {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                self.expand_dom(tp, td);
                                if let Some(ref p) = parent_rel {
                                    self.expanded_chapters.insert((
                                        tp.clone(),
                                        td.clone(),
                                        p.clone(),
                                    ));
                                }
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Chapter {
                                        project_slug: tp.clone(),
                                        dom_slug: td.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                },
                EntityRef::Chapter {
                    project_slug: sp,
                    dom_slug: sd,
                    rel_path: sr,
                    ..
                } => match &target {
                    EntityRef::Dom {
                        project_slug: tp,
                        slug: td,
                        ..
                    }
                    | EntityRef::Pdf {
                        project_slug: tp,
                        dom_slug: td,
                        ..
                    } => match self.repo.copy_chapter(&sp, &sd, &sr, tp, td, None) {
                        Ok(new_rel) => {
                            pasted += 1;
                            self.expand_project_ancestors(tp);
                            self.expand_project(tp);
                            self.expand_dom(tp, td);
                            if first_pasted.is_none() {
                                first_pasted = Some(EntityRef::Chapter {
                                    project_slug: tp.clone(),
                                    dom_slug: td.clone(),
                                    display_name: new_rel.clone(),
                                    rel_path: new_rel,
                                });
                            }
                        }
                        Err(err) => errors.push(err.to_string()),
                    },
                    EntityRef::Chapter {
                        project_slug: tp,
                        dom_slug: td,
                        rel_path: tr,
                        ..
                    } => {
                        let parent_rel = match placement {
                            PastePlacement::Nested => Some(tr.clone()),
                            PastePlacement::SameLevel => {
                                crate::domain::chapter::parent_chapter_rel(tr)
                            }
                        };
                        match self.repo.copy_chapter(
                            &sp,
                            &sd,
                            &sr,
                            tp,
                            td,
                            parent_rel.as_deref(),
                        ) {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                self.expand_dom(tp, td);
                                if let Some(ref p) = parent_rel {
                                    self.expanded_chapters.insert((
                                        tp.clone(),
                                        td.clone(),
                                        p.clone(),
                                    ));
                                }
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Chapter {
                                        project_slug: tp.clone(),
                                        dom_slug: td.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                    EntityRef::Project { slug: tp, .. } => {
                        match self.repo.copy_chapter_to_note(&sp, &sd, &sr, tp, None) {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Note {
                                        project_slug: tp.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                    EntityRef::Note {
                        project_slug: tp,
                        rel_path: tr,
                        ..
                    } => {
                        let parent_rel = match placement {
                            PastePlacement::Nested => Some(tr.clone()),
                            PastePlacement::SameLevel => Self::parent_note_rel(tr),
                        };
                        match self.repo.copy_chapter_to_note(
                            &sp,
                            &sd,
                            &sr,
                            tp,
                            parent_rel.as_deref(),
                        ) {
                            Ok(new_rel) => {
                                pasted += 1;
                                self.expand_project_ancestors(tp);
                                self.expand_project(tp);
                                if let Some(ref p) = parent_rel {
                                    self.expanded_notes.insert((tp.clone(), p.clone()));
                                }
                                if first_pasted.is_none() {
                                    first_pasted = Some(EntityRef::Note {
                                        project_slug: tp.clone(),
                                        display_name: new_rel.clone(),
                                        rel_path: new_rel,
                                    });
                                }
                            }
                            Err(err) => errors.push(err.to_string()),
                        }
                    }
                },
            }
        }

        if pasted > 0 {
            if let Err(err) = self.reload_tree() {
                self.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                return;
            }
            if let Some(first) = first_pasted {
                match first {
                    EntityRef::Project { slug, .. } => self.select_project(&slug),
                    EntityRef::Pdf {
                        project_slug,
                        dom_slug,
                        ..
                    }
                    | EntityRef::Dom {
                        project_slug,
                        slug: dom_slug,
                        ..
                    } => self.select_pdf(&project_slug, &dom_slug),
                    EntityRef::Note {
                        project_slug,
                        rel_path,
                        ..
                    } => self.select_note(&project_slug, &rel_path),
                    EntityRef::Chapter {
                        project_slug,
                        dom_slug,
                        rel_path,
                        ..
                    } => self.select_chapter(&project_slug, &dom_slug, &rel_path),
                }
            }
            self.trigger_auto_sync();
            if errors.is_empty() {
                self.set_status(StatusLevel::Info, format!("Pasted {pasted} item(s)"));
            } else {
                self.set_status(
                    StatusLevel::Error,
                    format!("Pasted {pasted} item(s); {} failed: {}", errors.len(), errors[0]),
                );
            }
        } else if let Some(err) = errors.into_iter().next() {
            self.set_status(StatusLevel::Error, err);
        }
    }

    fn handle_help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }
}
