use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image::DynamicImage;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;

use crate::command::{handlers, suggest_commands};
use crate::domain::{Underline, format_underline_quote};
use crate::editor::{
    ChapterEditor, DomEditor, PdfAnnotateState, ProjectEditor, RightEditor,
};
use crate::error::Result;
use crate::pdf::cache::{DEFAULT_RENDER_DPI, get_or_extract_bboxes, get_or_render_page};
use crate::pdf::overlay::{apply_underlines, draw_highlight_rect};
use crate::pdf::poppler::PopplerBackend;
use crate::pdf::{PageBBoxes, PdfBackend};
use crate::picker::{FilePicker, PickOutcome, SystemFilePicker};
use crate::storage::{Repository, fs as storage_fs};
use image::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
    ConfirmDelete,
    ConfirmQuit,
    Help,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Command => "COMMAND",
            Self::ConfirmDelete | Self::ConfirmQuit => "CONFIRM",
            Self::Help => "HELP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Browser,
    Preview,
    RightPanel,
}

impl Focus {
    pub fn next(self) -> Self {
        match self {
            Self::Browser => Self::Preview,
            Self::Preview => Self::RightPanel,
            Self::RightPanel => Self::Browser,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::Preview => "Preview",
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

impl EntityRef {
    pub fn display_kind(&self) -> &'static str {
        match self {
            Self::Project { .. } => "Project",
            Self::Dom { .. } => "DOM",
            Self::Pdf { .. } => "PDF",
            Self::Chapter { .. } => "Chapter",
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::Project { name, .. } => name,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RightPanelView {
    Welcome,
    OpenDom {
        project_slug: String,
        dom_slug: String,
    },
    Edit,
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
    pub bboxes: Vec<PageBBoxes>,
    pub base_image: Option<DynamicImage>,
    pub protocol: Option<StatefulProtocol>,
    pub page_underline_count: usize,
    pub annotate: PdfAnnotateState,
    pub last_error: Option<String>,
}

impl PdfViewerState {
    pub fn current_page_bboxes(&self) -> Option<&PageBBoxes> {
        self.bboxes.get(self.current_page.saturating_sub(1))
    }

    pub fn current_page_is_scanned(&self) -> bool {
        self.current_page_bboxes()
            .is_some_and(PageBBoxes::is_scanned)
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
    Underline {
        project_slug: String,
        dom_slug: String,
        underline_id: String,
        ref_count: usize,
    },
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
                format!("Delete project '{name}' ({slug}) and all its DOMs? [y/N]")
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

pub struct App {
    repo: Repository,
    pdf_backend: Arc<dyn PdfBackend>,
    file_picker: Arc<dyn FilePicker>,
    picker: Picker,
    pub pdf_viewer: Option<PdfViewerState>,
    pub active_editor: Option<RightEditor>,
    pub mode: Mode,
    pub focus: Focus,
    pub should_quit: bool,
    pub nodes: Vec<BrowserNode>,
    pub cursor: usize,
    pub count_buffer: String,
    pub pending_g: bool,
    pub command_input: String,
    pub command_history: Vec<String>,
    history_index: Option<usize>,
    pub status: Option<StatusMessage>,
    pub right_panel: RightPanelView,
    pub preview_scroll: usize,
    pub right_scroll: usize,
    pub pending_delete: Option<PendingDelete>,
    pub expanded_projects: HashSet<String>,
    pub expanded_doms: HashSet<(String, String)>,
    pub preview_text: String,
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
            file_picker: Arc::new(SystemFilePicker::new()),
            picker: Picker::from_fontsize((8, 16)),
            pdf_viewer: None,
            active_editor: None,
            mode: Mode::Normal,
            focus: Focus::Browser,
            should_quit: false,
            nodes: Vec::new(),
            cursor: 0,
            count_buffer: String::new(),
            pending_g: false,
            command_input: String::new(),
            command_history: Vec::new(),
            history_index: None,
            status: Some(StatusMessage {
                level: StatusLevel::Info,
                text: "Press / for commands (/project, /pdf, /open, /edit, /del, /help, /q)"
                    .to_owned(),
            }),
            right_panel: RightPanelView::Welcome,
            preview_scroll: 0,
            right_scroll: 0,
            pending_delete: None,
            expanded_projects: HashSet::new(),
            expanded_doms: HashSet::new(),
            preview_text: String::new(),
        };
        app.reload_tree()?;
        Ok(app)
    }

    pub fn repo(&self) -> &Repository {
        &self.repo
    }

    pub fn set_picker(&mut self, picker: Picker) {
        self.picker = picker;
    }

    pub fn set_file_picker(&mut self, file_picker: Arc<dyn FilePicker>) {
        self.file_picker = file_picker;
    }

    pub fn request_quit(&mut self) {
        if self.is_dirty() {
            self.mode = Mode::ConfirmQuit;
        } else {
            self.should_quit = true;
        }
    }

    /// Launches the external system file explorer/picker to select a PDF file, then imports/opens it.
    pub fn pick_and_open_pdf(&mut self, start_dir_arg: Option<&str>) {
        if self.active_project_slug().is_none() {
            self.set_status(
                StatusLevel::Error,
                "Create or select a project first with /project <name>",
            );
            return;
        }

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
                self.open_pdf_path(&path_str);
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

    pub fn is_dirty(&self) -> bool {
        self.active_editor
            .as_ref()
            .is_some_and(RightEditor::is_dirty)
    }

    /// Universal `/edit` command: activates the right-panel editor for the selected entity.
    pub fn edit_selected_entity(&mut self) {
        let Some(entity) = self.selected_entity() else {
            self.set_status(StatusLevel::Error, "No entity selected to edit");
            return;
        };

        match entity {
            EntityRef::Project { slug, .. } => match self.repo.load_project(&slug) {
                Ok(project) => {
                    self.active_editor = Some(RightEditor::Project(ProjectEditor::from_project(&project)));
                    self.right_panel = RightPanelView::Edit;
                    self.focus_right_panel();
                    self.set_status(
                        StatusLevel::Info,
                        format!("EDIT [Project]: {} (Ctrl-s or /w to save)", project.name),
                    );
                }
                Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
            },
            EntityRef::Dom {
                project_slug, slug, ..
            } => match self.repo.load_dom(&project_slug, &slug) {
                Ok(dom) => {
                    self.active_editor = Some(RightEditor::Dom(DomEditor::new(
                        project_slug,
                        dom.slug.clone(),
                        dom.title.clone(),
                        dom.chapters.clone(),
                    )));
                    self.right_panel = RightPanelView::Edit;
                    self.focus_right_panel();
                    self.set_status(
                        StatusLevel::Info,
                        format!("EDIT [DOM]: {} (Tab: chapters, Ctrl-s or /w: save)", dom.title),
                    );
                }
                Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
            },
            EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            } => match self.repo.load_chapter(&project_slug, &dom_slug, &rel_path) {
                Ok(content) => {
                    self.active_editor = Some(RightEditor::Chapter(ChapterEditor::new(
                        project_slug,
                        dom_slug,
                        rel_path.clone(),
                        &content,
                    )));
                    self.right_panel = RightPanelView::Edit;
                    self.focus_right_panel();
                    self.set_status(
                        StatusLevel::Info,
                        format!("EDIT [Chapter]: {rel_path} (i: insert, Ctrl-s or /w: save)"),
                    );
                }
                Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
            },
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            } => {
                let already_open = self
                    .pdf_viewer
                    .as_ref()
                    .is_some_and(|v| v.project_slug == project_slug && v.dom_slug == dom_slug);
                if !already_open {
                    self.open_dom_pdf(&project_slug, &dom_slug);
                }
                if let Some(viewer) = self.pdf_viewer.as_mut() {
                    if viewer.current_page_is_scanned() {
                        self.set_status(
                            StatusLevel::Error,
                            "Scanned PDF (no text layer): text-snapped underlining unavailable",
                        );
                        return;
                    }
                    viewer.annotate.active = true;
                    if let Some(page) = viewer.bboxes.get(viewer.current_page.saturating_sub(1)) {
                        viewer.annotate.clamp(page);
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
        }
    }

    pub fn save_active_editor(&mut self) {
        let Some(editor) = self.active_editor.clone() else {
            self.set_status(StatusLevel::Info, "No active editor to save");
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
                        self.refresh_preview();
                        self.set_status(StatusLevel::Info, format!("Saved {}", ch_ed.rel_path));
                    }
                    Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
                }
            }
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
        let chapter_ref = self
            .repo
            .load_dom(&project_slug, &dom_slug)
            .ok()
            .and_then(|d| d.chapters.last().cloned());

        let ul = match Underline::new(page_num, rects, quote.clone(), "yellow", chapter_ref) {
            Ok(u) => u,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };

        match self.repo.add_underline(&project_slug, &dom_slug, ul) {
            Ok(saved) => {
                if let Some(v) = self.pdf_viewer.as_mut() {
                    v.annotate.active_underline_id = Some(saved.id.clone());
                    v.annotate.visual_anchor = None;
                }
                self.reload_pdf_page_image();
                self.refresh_preview();
                self.set_status(
                    StatusLevel::Info,
                    format!("Underlined \"{quote}\" ({})", saved.id),
                );
            }
            Err(err) => self.set_status(StatusLevel::Error, err.to_string()),
        }
    }

    /// Appends the active underline quote and `copinote://ul/<id>` link to the DOM's last chapter.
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
        let annotations = match self.repo.load_annotations(&project_slug, &dom_slug) {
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

        let dom = match self.repo.load_dom(&project_slug, &dom_slug) {
            Ok(d) => d,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };
        let Some(chapter_rel) = dom.chapters.last().cloned() else {
            self.set_status(
                StatusLevel::Error,
                "No chapter exists yet — create one with /chapter <title>",
            );
            return;
        };

        let mut content = match self.repo.load_chapter(&project_slug, &dom_slug, &chapter_rel) {
            Ok(c) => c,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };
        if !content.ends_with('\n') {
            content.push('\n');
        }
        content.push('\n');
        content.push_str(&format_underline_quote(ul.page, &ul.id, &ul.quote));

        if let Err(err) = self
            .repo
            .save_chapter(&project_slug, &dom_slug, &chapter_rel, &content)
        {
            self.set_status(StatusLevel::Error, err.to_string());
            return;
        }
        self.refresh_preview();
        self.set_status(
            StatusLevel::Info,
            format!("Cited {} in {chapter_rel}", ul.id),
        );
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
            Some(EntityRef::Dom { project_slug, .. })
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
    pub fn open_pdf_path(&mut self, raw_path: &str) {
        let Some(project_slug) = self.active_project_slug() else {
            self.set_status(
                StatusLevel::Error,
                "Create or select a project first with /project <name>",
            );
            return;
        };

        let source_path = PathBuf::from(raw_path);
        if !source_path.exists() {
            self.set_status(
                StatusLevel::Error,
                format!("PDF file not found: {}", source_path.display()),
            );
            return;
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
            return;
        }

        let sha256 = match storage_fs::sha256_file(&source_path) {
            Ok(h) => h,
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };

        let dom = match self.repo.find_dom_by_pdf_sha256(&project_slug, &sha256) {
            Ok(Some(existing)) => existing,
            Ok(None) => {
                let page_count = match self.pdf_backend.page_count(&source_path) {
                    Ok(n) => n,
                    Err(err) => {
                        self.set_status(StatusLevel::Error, err.to_string());
                        return;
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
                        return;
                    }
                }
            }
            Err(err) => {
                self.set_status(StatusLevel::Error, err.to_string());
                return;
            }
        };

        self.open_dom_pdf(&project_slug, &dom.slug);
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

        let sha_mismatch = storage_fs::sha256_file(&pdf_path)
            .map(|h| h != dom.pdf_sha256)
            .unwrap_or(false);

        let page_count = if dom.page_count > 0 {
            dom.page_count
        } else {
            self.pdf_backend.page_count(&pdf_path).unwrap_or(1).max(1)
        };

        let bboxes = get_or_extract_bboxes(self.pdf_backend.as_ref(), &pdf_path, &cache_dir)
            .unwrap_or_default();

        self.pdf_viewer = Some(PdfViewerState {
            project_slug: project_slug.to_owned(),
            dom_slug: dom.slug.clone(),
            dom_title: dom.title.clone(),
            pdf_path,
            cache_dir,
            page_count,
            current_page: 1,
            dpi: DEFAULT_RENDER_DPI,
            bboxes,
            base_image: None,
            protocol: None,
            page_underline_count: 0,
            annotate: PdfAnnotateState::default(),
            last_error: None,
        });

        self.reload_pdf_page_image();
        self.expand_dom(project_slug, &dom.slug);
        let _ = self.reload_tree();
        self.select_pdf(project_slug, &dom.slug);
        self.right_panel = RightPanelView::OpenDom {
            project_slug: project_slug.to_owned(),
            dom_slug: dom.slug.clone(),
        };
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
            self.set_status(
                StatusLevel::Info,
                format!("Opened '{}' (page 1/{page_count}, read-only)", dom.title),
            );
        }
    }

    pub fn reload_pdf_page_image(&mut self) {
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
                viewer.base_image = None;
                viewer.protocol = None;
                return;
            }
        };

        let base = match image::open(&png_path) {
            Ok(img) => img,
            Err(err) => {
                viewer.last_error = Some(format!("Failed to decode {}: {err}", png_path.display()));
                viewer.base_image = None;
                viewer.protocol = None;
                return;
            }
        };

        let annotations = self
            .repo
            .load_annotations(&viewer.project_slug, &viewer.dom_slug)
            .ok();
        let page_underlines = annotations
            .as_ref()
            .map(|a| a.for_page(viewer.current_page))
            .unwrap_or_default();
        viewer.page_underline_count = page_underlines.len();

        let active_id = viewer.annotate.active_underline_id.as_deref();
        let mut composited = apply_underlines(&base, &page_underlines, active_id);

        if viewer.annotate.active
            && let Some(page_bboxes) = viewer.bboxes.get(viewer.current_page.saturating_sub(1))
        {
            let (sel_rects, _) = viewer.annotate.selection_rects_and_quote(page_bboxes);
            if !sel_rects.is_empty() {
                let mut rgba = composited.to_rgba8();
                for rect in sel_rects {
                    draw_highlight_rect(&mut rgba, rect, Rgba([0, 190, 255, 80]));
                }
                composited = DynamicImage::ImageRgba8(rgba);
            }
        }

        viewer.protocol = Some(self.picker.new_resize_protocol(composited));
        viewer.base_image = Some(base);
        viewer.last_error = None;
        self.prefetch_adjacent_pages();
    }

    /// Best-effort background pre-rendering for `current_page - 1` and `current_page + 1`.
    fn prefetch_adjacent_pages(&self) {
        let Some(viewer) = self.pdf_viewer.as_ref() else {
            return;
        };
        let mut pages = Vec::new();
        if viewer.current_page > 1 {
            pages.push(viewer.current_page - 1);
        }
        if viewer.current_page < viewer.page_count {
            pages.push(viewer.current_page + 1);
        }
        if pages.is_empty() {
            return;
        }

        let backend = Arc::clone(&self.pdf_backend);
        let pdf_path = viewer.pdf_path.clone();
        let cache_dir = viewer.cache_dir.clone();
        let dpi = viewer.dpi;
        std::thread::spawn(move || {
            for page in pages {
                let _ = get_or_render_page(backend.as_ref(), &pdf_path, &cache_dir, page, dpi);
            }
        });
    }

    pub fn pdf_goto_page(&mut self, page: usize) {
        let Some(viewer) = self.pdf_viewer.as_mut() else {
            return;
        };
        let clamped = page.clamp(1, viewer.page_count.max(1));
        if clamped != viewer.current_page {
            viewer.current_page = clamped;
            viewer.annotate.reset_cursor();
            self.reload_pdf_page_image();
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
        self.expanded_projects.insert(project_slug.to_owned());
    }

    pub fn expand_dom(&mut self, project_slug: &str, dom_slug: &str) {
        self.expanded_projects.insert(project_slug.to_owned());
        self.expanded_doms
            .insert((project_slug.to_owned(), dom_slug.to_owned()));
    }

    pub fn reload_tree(&mut self) -> Result<()> {
        let prev_entity = self.selected_entity();
        let mut nodes = Vec::new();

        for project in self.repo.list_projects()? {
            let p_expanded = self.expanded_projects.contains(&project.slug);
            let doms = self.repo.list_doms(&project.slug)?;
            nodes.push(BrowserNode {
                depth: 0,
                expandable: !doms.is_empty(),
                expanded: p_expanded,
                entity: EntityRef::Project {
                    slug: project.slug.clone(),
                    name: project.name.clone(),
                },
            });

            if p_expanded {
                for dom in doms {
                    let key = (project.slug.clone(), dom.slug.clone());
                    let d_expanded = self.expanded_doms.contains(&key);
                    nodes.push(BrowserNode {
                        depth: 1,
                        expandable: true,
                        expanded: d_expanded,
                        entity: EntityRef::Dom {
                            project_slug: project.slug.clone(),
                            slug: dom.slug.clone(),
                            title: dom.title.clone(),
                        },
                    });

                    if d_expanded {
                        nodes.push(BrowserNode {
                            depth: 2,
                            expandable: false,
                            expanded: false,
                            entity: EntityRef::Pdf {
                                project_slug: project.slug.clone(),
                                dom_slug: dom.slug.clone(),
                                filename: dom.pdf_file.clone(),
                            },
                        });
                        for rel_path in dom.chapters {
                            let display_name = rel_path
                                .rsplit('/')
                                .next()
                                .unwrap_or(&rel_path)
                                .to_owned();
                            nodes.push(BrowserNode {
                                depth: 2,
                                expandable: false,
                                expanded: false,
                                entity: EntityRef::Chapter {
                                    project_slug: project.slug.clone(),
                                    dom_slug: dom.slug.clone(),
                                    rel_path,
                                    display_name,
                                },
                            });
                        }
                    }
                }
            }
        }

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

    pub fn selected_entity(&self) -> Option<EntityRef> {
        self.nodes.get(self.cursor).map(|n| n.entity.clone())
    }

    pub fn selected_dom_context(&self) -> Option<(String, String)> {
        match self.selected_entity()? {
            EntityRef::Project { .. } => None,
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

    pub fn select_chapter(&mut self, project_slug: &str, dom_slug: &str, rel_path: &str) {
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
        self.preview_scroll = 0;
        self.preview_text = match self.selected_entity() {
            None => "No projects yet.\n\nUse /project <name> to create your first project."
                .to_owned(),
            Some(EntityRef::Project { slug, name }) => match self.repo.load_project(&slug) {
                Ok(project) => {
                    let dom_count = self
                        .repo
                        .list_doms(&slug)
                        .map(|doms| doms.len())
                        .unwrap_or(0);
                    let desc = if project.description.is_empty() {
                        "(no description)"
                    } else {
                        project.description.as_str()
                    };
                    format!(
                        "Project: {name}\nSlug: {slug}\nDOMs: {dom_count}\n\n{desc}\n\nPath: {}",
                        self.repo.project_dir(&slug).display()
                    )
                }
                Err(err) => format!("Failed to load project: {err}"),
            },
            Some(EntityRef::Dom {
                project_slug, slug, ..
            }) => match self.repo.load_dom(&project_slug, &slug) {
                Ok(dom) => {
                    let ul_count = self
                        .repo
                        .load_annotations(&project_slug, &slug)
                        .map(|a| a.underlines.len())
                        .unwrap_or(0);
                    format!(
                        "DOM: {}\nSlug: {}\nPDF: {} ({} pages)\nChapters: {}\nUnderlines: {}\n\nSource: {}",
                        dom.title,
                        dom.slug,
                        dom.pdf_file,
                        dom.page_count,
                        dom.chapters.len(),
                        ul_count,
                        dom.source_path
                    )
                }
                Err(err) => format!("Failed to load DOM: {err}"),
            },
            Some(EntityRef::Pdf {
                project_slug,
                dom_slug,
                filename,
            }) => match self.repo.load_dom(&project_slug, &dom_slug) {
                Ok(dom) => {
                    let ul_count = self
                        .repo
                        .load_annotations(&project_slug, &dom_slug)
                        .map(|a| a.underlines.len())
                        .unwrap_or(0);
                    format!(
                        "PDF: {filename} (read-only)\nPages: {}\nSHA-256: {}...\nUnderlines: {}\n\nRun /open to view, /edit to annotate.",
                        dom.page_count,
                        &dom.pdf_sha256[..dom.pdf_sha256.len().min(12)],
                        ul_count
                    )
                }
                Err(err) => format!("Failed to load PDF metadata: {err}"),
            },
            Some(EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            }) => self
                .repo
                .load_chapter(&project_slug, &dom_slug, &rel_path)
                .unwrap_or_else(|err| format!("Failed to load chapter: {err}")),
        };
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
            Focus::Preview => {
                self.preview_scroll = self.preview_scroll.saturating_add(count);
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(viewer) = &self.pdf_viewer
                {
                    let target = viewer.current_page.saturating_add(count);
                    self.pdf_goto_page(target);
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
            Focus::Preview => {
                self.preview_scroll = self.preview_scroll.saturating_sub(count);
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(viewer) = &self.pdf_viewer
                {
                    let target = viewer.current_page.saturating_sub(count);
                    self.pdf_goto_page(target);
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
            Focus::Preview => self.preview_scroll = 0,
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. }) {
                    self.pdf_goto_page(1);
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
            Focus::Preview => {
                self.preview_scroll = self.preview_text.lines().count().saturating_sub(1);
            }
            Focus::RightPanel => {
                if matches!(self.right_panel, RightPanelView::OpenDom { .. })
                    && let Some(last) = self.pdf_viewer.as_ref().map(|v| v.page_count)
                {
                    self.pdf_goto_page(last);
                }
            }
        }
    }

    fn expand_or_open_current(&mut self) {
        let Some(entity) = self.selected_entity() else {
            return;
        };
        match entity {
            EntityRef::Project { slug, .. } => {
                self.expanded_projects.insert(slug);
                let _ = self.reload_tree();
            }
            EntityRef::Dom {
                project_slug, slug, ..
            } => {
                self.expanded_doms.insert((project_slug, slug));
                let _ = self.reload_tree();
            }
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            } => {
                self.open_dom_pdf(&project_slug, &dom_slug);
            }
            EntityRef::Chapter { .. } => {
                self.focus = Focus::Preview;
            }
        }
    }

    fn collapse_current(&mut self) {
        let Some(entity) = self.selected_entity() else {
            return;
        };
        match entity {
            EntityRef::Project { slug, .. } => {
                self.expanded_projects.remove(&slug);
                let _ = self.reload_tree();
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
            EntityRef::Pdf {
                project_slug,
                dom_slug,
                ..
            }
            | EntityRef::Chapter {
                project_slug,
                dom_slug,
                ..
            } => {
                if let Some(idx) = self.nodes.iter().position(|n| {
                    matches!(
                        &n.entity,
                        EntityRef::Dom { project_slug: p, slug: d, .. }
                        if p == &project_slug && d == &dom_slug
                    )
                }) {
                    self.cursor = idx;
                    self.refresh_preview();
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
                    self.expanded_doms.retain(|(p, _)| p != &slug);
                    self.repo
                        .delete_project(&slug)
                        .map(|()| format!("Deleted project '{name}'"))
                }
                EntityRef::Dom {
                    project_slug,
                    slug,
                    title,
                } => {
                    self.expanded_doms
                        .remove(&(project_slug.clone(), slug.clone()));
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
                } => self
                    .repo
                    .delete_chapter(&project_slug, &dom_slug, &rel_path)
                    .map(|()| format!("Deleted chapter '{rel_path}'")),
            },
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
            Mode::ConfirmDelete => self.handle_confirm_key(key),
            Mode::ConfirmQuit => self.handle_confirm_quit_key(key),
            Mode::Help => self.handle_help_key(key),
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
            match key.code {
                KeyCode::Char('c') => {
                    self.should_quit = true;
                    return;
                }
                KeyCode::Char('s') => {
                    self.save_active_editor();
                    return;
                }
                KeyCode::Char('d') => {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.move_down(5);
                    return;
                }
                KeyCode::Char('u') => {
                    self.pending_g = false;
                    self.count_buffer.clear();
                    self.move_up(5);
                    return;
                }
                _ => {}
            }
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

        match key.code {
            KeyCode::Char('/') => {
                self.pending_g = false;
                self.count_buffer.clear();
                self.command_input.clear();
                self.history_index = None;
                self.mode = Mode::Command;
            }
            KeyCode::Char(d) if d.is_ascii_digit() => {
                // Leading '0' does not start a count in Vim.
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
            KeyCode::PageDown => {
                self.pending_g = false;
                let count = self.take_count();
                self.move_down(count);
            }
            KeyCode::PageUp => {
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
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => {
                self.pending_g = false;
                self.count_buffer.clear();
                if self.focus == Focus::Browser {
                    self.expand_or_open_current();
                } else if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                {
                    self.move_down(1);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                self.pending_g = false;
                self.count_buffer.clear();
                if self.focus == Focus::Browser {
                    self.collapse_current();
                } else if self.focus == Focus::RightPanel
                    && matches!(self.right_panel, RightPanelView::OpenDom { .. })
                {
                    self.move_up(1);
                }
            }
            KeyCode::Tab => {
                self.pending_g = false;
                self.count_buffer.clear();
                self.focus = self.focus.next();
            }
            KeyCode::Esc => {
                self.pending_g = false;
                self.count_buffer.clear();
            }
            _ => {
                self.pending_g = false;
            }
        }
    }

    fn handle_command_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.command_input.clear();
                self.history_index = None;
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => {
                let raw = self.command_input.clone();
                self.command_input.clear();
                self.history_index = None;
                self.mode = Mode::Normal;
                if !raw.trim().is_empty() {
                    self.command_history.push(raw.clone());
                }
                handlers::execute_raw(self, &raw);
            }
            KeyCode::Backspace => {
                self.command_input.pop();
            }
            KeyCode::Tab => {
                let suggestions = suggest_commands(&self.command_input);
                if let Some((usage, _)) = suggestions.first() {
                    let cmd_word = usage.split_whitespace().next().unwrap_or("");
                    if !cmd_word.is_empty() {
                        self.command_input = if usage.contains(' ') {
                            format!("{cmd_word} ")
                        } else {
                            cmd_word.to_owned()
                        };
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
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.command_input.push(c);
            }
            _ => {}
        }
    }

    fn handle_right_editor_key(&mut self, key: KeyEvent) {
        // Tab from non-form editors cycles focus; `/` enters Command mode when not inserting.
        let is_inserting_chapter = matches!(
            self.active_editor,
            Some(RightEditor::Chapter(ref ch)) if ch.insert_mode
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
                    self.command_input.clear();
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
                    self.command_input.clear();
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
            Some(RightEditor::Chapter(ch)) => {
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

                match key.code {
                    KeyCode::Char('/') => {
                        ch.pending_g = false;
                        ch.count_buffer.clear();
                        self.command_input.clear();
                        self.mode = Mode::Command;
                    }
                    KeyCode::Tab => {
                        self.focus = self.focus.next();
                    }
                    KeyCode::Char('i') => ch.insert_mode = true,
                    KeyCode::Char('a') => {
                        ch.move_right();
                        ch.insert_mode = true;
                    }
                    KeyCode::Char('o') => ch.open_line_below(),
                    KeyCode::Char('O') => ch.open_line_above(),
                    KeyCode::Char('x') => ch.delete_char(),
                    KeyCode::Char(d) if d.is_ascii_digit() => {
                        if d != '0' || !ch.count_buffer.is_empty() {
                            ch.count_buffer.push(d);
                            ch.pending_g = false;
                        } else {
                            ch.col = 0;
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
                    KeyCode::Char('$') => {
                        ch.col = ch.current_line_len().saturating_sub(1);
                    }
                    KeyCode::Char('g') => {
                        if ch.pending_g {
                            ch.pending_g = false;
                            ch.jump_top();
                        } else {
                            ch.pending_g = true;
                        }
                    }
                    KeyCode::Char('G') => {
                        ch.pending_g = false;
                        ch.jump_bottom();
                    }
                    KeyCode::Enter => {
                        if let Some(ul_id) = ch.underline_id_at_cursor() {
                            let p = ch.project_slug.clone();
                            let d = ch.dom_slug.clone();
                            self.jump_to_underline(&p, &d, &ul_id);
                        }
                    }
                    KeyCode::Esc => {
                        ch.pending_g = false;
                        ch.count_buffer.clear();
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
                if let Some(viewer) = self.pdf_viewer.as_mut() {
                    if viewer.annotate.visual_anchor.is_some() {
                        viewer.annotate.visual_anchor = None;
                    } else {
                        viewer.annotate.active = false;
                        self.set_status(StatusLevel::Info, "Exited PDF annotate mode (read-only)");
                    }
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.bboxes.get(viewer.current_page.saturating_sub(1))
                {
                    viewer.annotate.move_word_left(page);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.bboxes.get(viewer.current_page.saturating_sub(1))
                {
                    viewer.annotate.move_word_right(page);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.bboxes.get(viewer.current_page.saturating_sub(1))
                {
                    viewer.annotate.move_line_down(page, count);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let count = self.take_count();
                if let Some(viewer) = self.pdf_viewer.as_mut()
                    && let Some(page) = viewer.bboxes.get(viewer.current_page.saturating_sub(1))
                {
                    viewer.annotate.move_line_up(page, count);
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('v') => {
                if let Some(viewer) = self.pdf_viewer.as_mut() {
                    viewer.annotate.toggle_visual();
                }
                self.reload_pdf_page_image();
                true
            }
            KeyCode::Char('u') => {
                self.underline_selection();
                true
            }
            KeyCode::Char('c') => {
                self.cite_active_underline_to_chapter();
                true
            }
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

    fn handle_help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }
}
