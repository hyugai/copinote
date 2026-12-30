use std::fs as std_fs;
use std::path::{Path, PathBuf};

use crate::config::{
    ANNOTATIONS_FILE, CACHE_DIR_NAME, CHAPTERS_DIR_NAME, Config, DOM_MANIFEST_FILE,
    DOMS_DIR_NAME, NOTES_DIR_NAME, PROJECT_MANIFEST_FILE,
};
use crate::domain::chapter::{
    count_underline_quote_refs, extract_underline_links, parse_chapter_index,
    parse_legacy_chapter_rename, remove_underline_quote, remove_underline_references,
};
use crate::domain::{
    AnnotationsFile, Chapter, Dom, Note, Project, Underline, derive_note_title, note_child_dir_rel,
};
use crate::error::{Result, StorageError};
use crate::storage::fs;

#[derive(Debug, Clone)]
pub struct Repository {
    config: Config,
}

impl Repository {
    /// Initializes `.copinote/` and its `projects/` directory if they do not exist.
    pub fn init(config: Config) -> Result<Self> {
        fs::ensure_dir(&config.storage_root)?;
        fs::ensure_dir(&config.projects_dir())?;
        Ok(Self { config })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    // --- Path helpers ---

    pub fn project_dir(&self, project_slug: &str) -> PathBuf {
        self.config.projects_dir().join(project_slug)
    }

    pub fn project_manifest_path(&self, project_slug: &str) -> PathBuf {
        self.project_dir(project_slug).join(PROJECT_MANIFEST_FILE)
    }

    pub fn doms_dir(&self, project_slug: &str) -> PathBuf {
        self.project_dir(project_slug).join(DOMS_DIR_NAME)
    }

    pub fn dom_dir(&self, project_slug: &str, dom_slug: &str) -> PathBuf {
        self.doms_dir(project_slug).join(dom_slug)
    }

    pub fn dom_manifest_path(&self, project_slug: &str, dom_slug: &str) -> PathBuf {
        self.dom_dir(project_slug, dom_slug).join(DOM_MANIFEST_FILE)
    }

    pub fn dom_annotations_path(&self, project_slug: &str, dom_slug: &str) -> PathBuf {
        self.dom_dir(project_slug, dom_slug).join(ANNOTATIONS_FILE)
    }

    pub fn dom_cache_dir(&self, project_slug: &str, dom_slug: &str) -> PathBuf {
        self.dom_dir(project_slug, dom_slug).join(CACHE_DIR_NAME)
    }

    pub fn dom_chapters_dir(&self, project_slug: &str, dom_slug: &str) -> PathBuf {
        self.dom_dir(project_slug, dom_slug).join(CHAPTERS_DIR_NAME)
    }

    pub fn dom_pdf_path(&self, project_slug: &str, dom: &Dom) -> PathBuf {
        self.dom_dir(project_slug, &dom.slug).join(&dom.pdf_file)
    }

    pub fn notes_dir(&self, project_slug: &str) -> PathBuf {
        self.project_dir(project_slug).join(NOTES_DIR_NAME)
    }

    pub fn note_path(&self, project_slug: &str, rel_path: &str) -> PathBuf {
        self.project_dir(project_slug).join(rel_path)
    }

    pub fn chapter_path(&self, project_slug: &str, dom_slug: &str, rel_path: &str) -> PathBuf {
        self.dom_dir(project_slug, dom_slug).join(rel_path)
    }

    // --- Note CRUD (independent or nested under another note) ---

    pub fn create_note(
        &self,
        project_slug: &str,
        parent_rel_path: Option<&str>,
        title: &str,
    ) -> Result<Note> {
        let _ = self.load_project(project_slug)?;
        if let Some(parent) = parent_rel_path {
            let parent_path = self.note_path(project_slug, parent);
            if !parent_path.exists() {
                return Err(StorageError::NoteNotFound {
                    project: project_slug.to_owned(),
                    note: parent.to_owned(),
                });
            }
        }

        let note = Note::new(parent_rel_path, title)?;
        let path = self.note_path(project_slug, &note.rel_path);
        if path.exists() {
            return Err(StorageError::NoteAlreadyExists {
                project: project_slug.to_owned(),
                note: note.rel_path,
            });
        }
        fs::atomic_write_string(&path, &note.content)?;
        Ok(note)
    }

    pub fn list_notes(&self, project_slug: &str) -> Result<Vec<Note>> {
        let _ = self.load_project(project_slug)?;
        let notes_dir = self.notes_dir(project_slug);
        if !notes_dir.exists() {
            return Ok(Vec::new());
        }
        self.read_notes_recursive(project_slug, &notes_dir, NOTES_DIR_NAME)
    }

    fn read_notes_recursive(
        &self,
        project_slug: &str,
        dir: &Path,
        rel_prefix: &str,
    ) -> Result<Vec<Note>> {
        let mut files = Vec::new();
        let entries = std_fs::read_dir(dir).map_err(|source| StorageError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| StorageError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                let rel_path = format!("{rel_prefix}/{name}");
                let content = fs::read_to_string(&path)?;
                let title = derive_note_title(&rel_path, &content);
                let child_rel_dir = note_child_dir_rel(&rel_path).to_owned();
                let child_dir = self.project_dir(project_slug).join(&child_rel_dir);
                let children = if child_dir.is_dir() {
                    self.read_notes_recursive(project_slug, &child_dir, &child_rel_dir)?
                } else {
                    Vec::new()
                };
                files.push(Note {
                    rel_path,
                    title,
                    content,
                    children,
                });
            }
        }
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(files)
    }

    pub fn load_note(&self, project_slug: &str, rel_path: &str) -> Result<String> {
        let _ = self.load_project(project_slug)?;
        let path = self.note_path(project_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::NoteNotFound {
                project: project_slug.to_owned(),
                note: rel_path.to_owned(),
            });
        }
        fs::read_to_string(&path)
    }

    pub fn save_note(&self, project_slug: &str, rel_path: &str, content: &str) -> Result<()> {
        let _ = self.load_project(project_slug)?;
        let path = self.note_path(project_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::NoteNotFound {
                project: project_slug.to_owned(),
                note: rel_path.to_owned(),
            });
        }
        fs::atomic_write_string(&path, content)
    }

    /// Deletes a note `.md` file and cascades to its nested child directory if present.
    pub fn delete_note(&self, project_slug: &str, rel_path: &str) -> Result<()> {
        let _ = self.load_project(project_slug)?;
        let path = self.note_path(project_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::NoteNotFound {
                project: project_slug.to_owned(),
                note: rel_path.to_owned(),
            });
        }
        fs::remove_file(&path)?;
        let child_dir = self.project_dir(project_slug).join(note_child_dir_rel(rel_path));
        if child_dir.is_dir() {
            fs::remove_dir_all(&child_dir)?;
        }
        Ok(())
    }

    // --- Project CRUD ---

    pub fn create_project(&self, name: &str, description: &str) -> Result<Project> {
        self.create_project_under(name, description, None)
    }

    pub fn create_project_under(
        &self,
        name: &str,
        description: &str,
        parent_slug: Option<&str>,
    ) -> Result<Project> {
        if let Some(parent) = parent_slug
            && !self.project_manifest_path(parent).exists()
        {
            return Err(StorageError::ProjectNotFound(parent.to_owned()));
        }
        let project = Project::new_with_parent(name, description, parent_slug.map(str::to_owned))?;
        let dir = self.project_dir(&project.slug);
        if dir.exists() {
            return Err(StorageError::ProjectAlreadyExists(project.slug));
        }

        fs::ensure_dir(&dir)?;
        fs::ensure_dir(&dir.join(DOMS_DIR_NAME))?;
        fs::write_toml(&self.project_manifest_path(&project.slug), &project)?;
        Ok(project)
    }

    /// Returns direct child projects of `parent_slug` (or root projects when `None`).
    pub fn list_child_projects(&self, parent_slug: Option<&str>) -> Result<Vec<Project>> {
        Ok(self
            .list_projects()?
            .into_iter()
            .filter(|p| p.parent.as_deref() == parent_slug)
            .collect())
    }

    /// Returns all descendant project slugs of `project_slug` (cycle-safe, depth-first).
    pub fn descendant_project_slugs(&self, project_slug: &str) -> Result<Vec<String>> {
        let all = self.list_projects()?;
        let mut visited = std::collections::HashSet::new();
        visited.insert(project_slug.to_owned());
        let mut stack = vec![project_slug.to_owned()];
        let mut out = Vec::new();
        while let Some(cur) = stack.pop() {
            for p in &all {
                if p.parent.as_deref() == Some(cur.as_str()) && visited.insert(p.slug.clone()) {
                    out.push(p.slug.clone());
                    stack.push(p.slug.clone());
                }
            }
        }
        Ok(out)
    }

    pub fn load_project(&self, project_slug: &str) -> Result<Project> {
        let manifest = self.project_manifest_path(project_slug);
        if !manifest.exists() {
            return Err(StorageError::ProjectNotFound(project_slug.to_owned()));
        }
        fs::read_toml(&manifest)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let projects_dir = self.config.projects_dir();
        if !projects_dir.exists() {
            return Ok(Vec::new());
        }

        let mut projects = Vec::new();
        let entries = std_fs::read_dir(&projects_dir).map_err(|source| StorageError::Io {
            path: projects_dir.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| StorageError::Io {
                path: projects_dir.clone(),
                source,
            })?;
            let path = entry.path();
            if path.is_dir() && path.join(PROJECT_MANIFEST_FILE).exists() {
                projects.push(fs::read_toml::<Project>(&path.join(PROJECT_MANIFEST_FILE))?);
            }
        }
        projects.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(projects)
    }

    pub fn update_project(&self, current_slug: &str, mut project: Project) -> Result<Project> {
        let current_dir = self.project_dir(current_slug);
        if !current_dir.join(PROJECT_MANIFEST_FILE).exists() {
            return Err(StorageError::ProjectNotFound(current_slug.to_owned()));
        }

        project.touch();

        if project.slug != current_slug {
            let target_dir = self.project_dir(&project.slug);
            if target_dir.exists() {
                return Err(StorageError::ProjectAlreadyExists(project.slug));
            }
            fs::rename_path(&current_dir, &target_dir)?;
            // Propagate renamed parent slug to direct child projects.
            for mut child in self.list_projects()? {
                if child.parent.as_deref() == Some(current_slug) {
                    child.parent = Some(project.slug.clone());
                    child.touch();
                    fs::write_toml(&self.project_manifest_path(&child.slug), &child)?;
                }
            }
        }

        fs::write_toml(&self.project_manifest_path(&project.slug), &project)?;
        Ok(project)
    }

    pub fn delete_project(&self, project_slug: &str) -> Result<()> {
        let dir = self.project_dir(project_slug);
        if !dir.exists() {
            return Err(StorageError::ProjectNotFound(project_slug.to_owned()));
        }
        for desc_slug in self.descendant_project_slugs(project_slug)? {
            let desc_dir = self.project_dir(&desc_slug);
            if desc_dir.exists() {
                fs::remove_dir_all(&desc_dir)?;
            }
        }
        fs::remove_dir_all(&dir)
    }

    // --- DOM CRUD ---

    pub fn create_dom_from_pdf(
        &self,
        project_slug: &str,
        title: &str,
        source_pdf_path: &Path,
        page_count: usize,
    ) -> Result<Dom> {
        // Ensure parent project exists.
        let _ = self.load_project(project_slug)?;

        if !source_pdf_path.exists() {
            return Err(StorageError::SourcePdfNotFound(source_pdf_path.to_path_buf()));
        }
        let is_pdf = source_pdf_path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
        if !is_pdf {
            return Err(StorageError::InvalidPdfPath(source_pdf_path.to_path_buf()));
        }

        let sha256 = fs::sha256_file(source_pdf_path)?;
        let dom = Dom::new(
            title,
            source_pdf_path.display().to_string(),
            sha256.clone(),
            page_count,
        )?;
        let dir = self.dom_dir(project_slug, &dom.slug);
        if dir.exists() {
            return Err(StorageError::DomAlreadyExists {
                project: project_slug.to_owned(),
                dom: dom.slug,
            });
        }

        fs::ensure_dir(&dir)?;
        fs::ensure_dir(&self.dom_chapters_dir(project_slug, &dom.slug))?;
        fs::ensure_dir(&self.dom_cache_dir(project_slug, &dom.slug))?;
        fs::copy_pdf_readonly(source_pdf_path, &self.dom_pdf_path(project_slug, &dom))?;
        fs::write_toml(&self.dom_manifest_path(project_slug, &dom.slug), &dom)?;
        fs::write_json(
            &self.dom_annotations_path(project_slug, &dom.slug),
            &AnnotationsFile::new(sha256),
        )?;

        Ok(dom)
    }

    fn migrate_legacy_chapters(&self, project_slug: &str, dom: &mut Dom) -> Result<bool> {
        let mut renamed_pairs: Vec<(String, String)> = Vec::new();
        let mut changed = false;

        for rel in &mut dom.chapters {
            let Some(new_rel) = parse_legacy_chapter_rename(rel) else {
                continue;
            };
            let old_path = self.chapter_path(project_slug, &dom.slug, rel);
            let new_path = self.chapter_path(project_slug, &dom.slug, &new_rel);
            if old_path.exists() && !new_path.exists() {
                fs::rename_path(&old_path, &new_path)?;
                renamed_pairs.push((rel.clone(), new_rel.clone()));
                *rel = new_rel;
                changed = true;
            } else if !old_path.exists() && new_path.exists() {
                renamed_pairs.push((rel.clone(), new_rel.clone()));
                *rel = new_rel;
                changed = true;
            }
        }

        if changed {
            dom.touch();
            fs::write_toml(&self.dom_manifest_path(project_slug, &dom.slug), dom)?;

            let ann_path = self.dom_annotations_path(project_slug, &dom.slug);
            if ann_path.exists() {
                let mut annotations: AnnotationsFile = fs::read_json(&ann_path)?;
                let mut ann_changed = false;
                for ul in &mut annotations.underlines {
                    if let Some((_, new_rel)) = ul
                        .chapter
                        .as_deref()
                        .and_then(|cur| renamed_pairs.iter().find(|(old, _)| old == cur))
                    {
                        ul.chapter = Some(new_rel.clone());
                        ann_changed = true;
                    }
                }
                if ann_changed {
                    fs::write_json(&ann_path, &annotations)?;
                }
            }
        }

        Ok(changed)
    }

    pub fn load_dom(&self, project_slug: &str, dom_slug: &str) -> Result<Dom> {
        let manifest = self.dom_manifest_path(project_slug, dom_slug);
        if !manifest.exists() {
            return Err(StorageError::DomNotFound {
                project: project_slug.to_owned(),
                dom: dom_slug.to_owned(),
            });
        }
        let mut dom: Dom = fs::read_toml(&manifest)?;
        let _ = self.migrate_legacy_chapters(project_slug, &mut dom)?;
        Ok(dom)
    }

    pub fn list_doms(&self, project_slug: &str) -> Result<Vec<Dom>> {
        let _ = self.load_project(project_slug)?;
        let doms_dir = self.doms_dir(project_slug);
        if !doms_dir.exists() {
            return Ok(Vec::new());
        }

        let mut doms = Vec::new();
        let entries = std_fs::read_dir(&doms_dir).map_err(|source| StorageError::Io {
            path: doms_dir.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| StorageError::Io {
                path: doms_dir.clone(),
                source,
            })?;
            let path = entry.path();
            if path.is_dir() && path.join(DOM_MANIFEST_FILE).exists() {
                let mut dom: Dom = fs::read_toml(&path.join(DOM_MANIFEST_FILE))?;
                let _ = self.migrate_legacy_chapters(project_slug, &mut dom)?;
                doms.push(dom);
            }
        }
        doms.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(doms)
    }

    pub fn find_dom_by_pdf_sha256(
        &self,
        project_slug: &str,
        pdf_sha256: &str,
    ) -> Result<Option<Dom>> {
        let doms = self.list_doms(project_slug)?;
        Ok(doms.into_iter().find(|d| d.pdf_sha256 == pdf_sha256))
    }

    pub fn update_dom(&self, project_slug: &str, current_slug: &str, mut dom: Dom) -> Result<Dom> {
        let current_dir = self.dom_dir(project_slug, current_slug);
        if !current_dir.join(DOM_MANIFEST_FILE).exists() {
            return Err(StorageError::DomNotFound {
                project: project_slug.to_owned(),
                dom: current_slug.to_owned(),
            });
        }

        dom.touch();

        if dom.slug != current_slug {
            let target_dir = self.dom_dir(project_slug, &dom.slug);
            if target_dir.exists() {
                return Err(StorageError::DomAlreadyExists {
                    project: project_slug.to_owned(),
                    dom: dom.slug,
                });
            }
            fs::rename_path(&current_dir, &target_dir)?;
        }

        fs::write_toml(&self.dom_manifest_path(project_slug, &dom.slug), &dom)?;
        Ok(dom)
    }

    pub fn delete_dom(&self, project_slug: &str, dom_slug: &str) -> Result<()> {
        let dir = self.dom_dir(project_slug, dom_slug);
        if !dir.exists() {
            return Err(StorageError::DomNotFound {
                project: project_slug.to_owned(),
                dom: dom_slug.to_owned(),
            });
        }
        fs::remove_dir_all(&dir)
    }

    /// Compares `dom.source_path`'s SHA-256 against `dom.pdf_sha256` and atomically replaces
    /// the managed read-only `document.pdf` copy if the external source file changed.
    /// Returns `(source_found, updated)`.
    pub fn sync_dom_pdf_from_source(
        &self,
        project_slug: &str,
        dom_slug: &str,
    ) -> Result<(bool, bool)> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let source_path = Path::new(&dom.source_path);
        if !source_path.exists() {
            return Ok((false, false));
        }

        let new_sha = fs::sha256_file(source_path)?;
        if new_sha == dom.pdf_sha256 {
            return Ok((true, false));
        }

        let managed_pdf = self.dom_pdf_path(project_slug, &dom);
        fs::copy_pdf_readonly(source_path, &managed_pdf)?;

        dom.pdf_sha256 = new_sha.clone();
        dom.touch();
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;

        let ann_path = self.dom_annotations_path(project_slug, dom_slug);
        if ann_path.exists() {
            let mut anns: AnnotationsFile = fs::read_json(&ann_path)?;
            anns.pdf_sha256 = new_sha;
            fs::write_json(&ann_path, &anns)?;
        }

        Ok((true, true))
    }

    // --- Chapter CRUD ---

    pub fn create_chapter(
        &self,
        project_slug: &str,
        dom_slug: &str,
        title: &str,
    ) -> Result<Chapter> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let next_index = self.next_chapter_index(&dom);
        let chapter = Chapter::new(next_index, title)?;
        let path = self.chapter_path(project_slug, dom_slug, &chapter.rel_path);

        fs::atomic_write_string(&path, &chapter.content)?;
        dom.add_chapter_ref(&chapter.rel_path);
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(chapter)
    }

    fn unique_chapter_rel_path(&self, dom: &Dom, desired_rel: &str) -> String {
        if !dom.chapters.iter().any(|c| c == desired_rel) {
            return desired_rel.to_owned();
        }
        let stem = desired_rel.strip_suffix(".md").unwrap_or(desired_rel);
        for n in 2.. {
            let candidate = format!("{stem}-{n}.md");
            if !dom.chapters.iter().any(|c| c == &candidate) {
                return candidate;
            }
        }
        unreachable!("unbounded suffix range")
    }

    pub fn create_chapter_with_outline(
        &self,
        project_slug: &str,
        dom_slug: &str,
        title: &str,
        page: Option<usize>,
        subsections: &[String],
    ) -> Result<Chapter> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let next_index = self.next_chapter_index(&dom);
        let mut chapter = Chapter::new_with_outline(next_index, title, page, subsections)?;
        chapter.rel_path = self.unique_chapter_rel_path(&dom, &chapter.rel_path);
        let path = self.chapter_path(project_slug, dom_slug, &chapter.rel_path);

        fs::atomic_write_string(&path, &chapter.content)?;
        dom.add_chapter_ref(&chapter.rel_path);
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(chapter)
    }

    /// Creates a structured chapter Markdown file at an explicit relative path (supporting
    /// nested paths like `chapters/intro/background.md`).
    pub fn create_structured_chapter_at_rel(
        &self,
        project_slug: &str,
        dom_slug: &str,
        desired_rel_path: &str,
        title: &str,
        page: usize,
        underlines: &[&crate::domain::Underline],
    ) -> Result<Chapter> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let rel_path = self.unique_chapter_rel_path(&dom, desired_rel_path);
        let trimmed = title.trim().to_owned();
        let ch_start = page.max(1);
        let mut content = format!("---\npage: {ch_start}\n---\n\n# {trimmed}\n");
        for ul in underlines {
            content.push('\n');
            content.push_str(&crate::domain::format_underline_quote(
                ul.page, &ul.id, &ul.quote,
            ));
        }
        let path = self.chapter_path(project_slug, dom_slug, &rel_path);
        fs::atomic_write_string(&path, &content)?;
        dom.add_chapter_ref(&rel_path);
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(Chapter {
            rel_path,
            title: trimmed,
            content,
        })
    }

    /// Creates a structured chapter Markdown file from a recursive outline section,
    /// extracted PDF page text, and optional existing annotations.
    pub fn create_structured_chapter(
        &self,
        project_slug: &str,
        dom_slug: &str,
        section: &crate::domain::ChapterSection,
        end_page: usize,
        page_texts: &[String],
        annotations: Option<&AnnotationsFile>,
    ) -> Result<Chapter> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let next_index = self.next_chapter_index(&dom);
        let mut chapter =
            Chapter::new_structured(next_index, section, end_page, page_texts, annotations)?;
        chapter.rel_path = self.unique_chapter_rel_path(&dom, &chapter.rel_path);
        let path = self.chapter_path(project_slug, dom_slug, &chapter.rel_path);

        fs::atomic_write_string(&path, &chapter.content)?;
        dom.add_chapter_ref(&chapter.rel_path);
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(chapter)
    }

    fn next_chapter_index(&self, dom: &Dom) -> usize {
        let max_existing = dom
            .chapters
            .iter()
            .filter_map(|rel| {
                Path::new(rel)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(parse_chapter_index)
            })
            .max()
            .unwrap_or(0);
        max_existing + 1
    }

    pub fn load_chapter(
        &self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
    ) -> Result<String> {
        let _ = self.load_dom(project_slug, dom_slug)?;
        let path = self.chapter_path(project_slug, dom_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::ChapterNotFound {
                project: project_slug.to_owned(),
                dom: dom_slug.to_owned(),
                chapter: rel_path.to_owned(),
            });
        }
        fs::read_to_string(&path)
    }

    pub fn save_chapter(
        &self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
        content: &str,
    ) -> Result<()> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let path = self.chapter_path(project_slug, dom_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::ChapterNotFound {
                project: project_slug.to_owned(),
                dom: dom_slug.to_owned(),
                chapter: rel_path.to_owned(),
            });
        }
        fs::atomic_write_string(&path, content)?;
        dom.add_chapter_ref(rel_path);
        dom.touch();
        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(())
    }

    pub fn delete_chapter(
        &self,
        project_slug: &str,
        dom_slug: &str,
        rel_path: &str,
    ) -> Result<()> {
        let mut dom = self.load_dom(project_slug, dom_slug)?;
        let path = self.chapter_path(project_slug, dom_slug, rel_path);
        if !path.exists() {
            return Err(StorageError::ChapterNotFound {
                project: project_slug.to_owned(),
                dom: dom_slug.to_owned(),
                chapter: rel_path.to_owned(),
            });
        }
        fs::remove_file(&path)?;
        dom.remove_chapter_ref(rel_path);

        let child_dir_rel = crate::domain::chapter::chapter_child_dir_rel(rel_path).to_owned();
        let child_dir = self.dom_dir(project_slug, dom_slug).join(&child_dir_rel);
        if child_dir.is_dir() {
            let _ = std_fs::remove_dir_all(&child_dir);
        }
        let child_prefix = format!("{child_dir_rel}/");
        let child_refs: Vec<String> = dom
            .chapters
            .iter()
            .filter(|r| r.starts_with(&child_prefix))
            .cloned()
            .collect();
        for child_rel in child_refs {
            dom.remove_chapter_ref(&child_rel);
        }

        fs::write_toml(&self.dom_manifest_path(project_slug, dom_slug), &dom)?;
        Ok(())
    }

    // --- Annotations / Underlines CRUD ---

    pub fn load_annotations(
        &self,
        project_slug: &str,
        dom_slug: &str,
    ) -> Result<AnnotationsFile> {
        let dom = self.load_dom(project_slug, dom_slug)?;
        let path = self.dom_annotations_path(project_slug, dom_slug);
        if !path.exists() {
            return Ok(AnnotationsFile::new(dom.pdf_sha256));
        }
        fs::read_json(&path)
    }

    pub fn save_annotations(
        &self,
        project_slug: &str,
        dom_slug: &str,
        annotations: &AnnotationsFile,
    ) -> Result<()> {
        let _ = self.load_dom(project_slug, dom_slug)?;
        fs::write_json(
            &self.dom_annotations_path(project_slug, dom_slug),
            annotations,
        )
    }

    pub fn add_underline(
        &self,
        project_slug: &str,
        dom_slug: &str,
        underline: Underline,
    ) -> Result<Underline> {
        let mut annotations = self.load_annotations(project_slug, dom_slug)?;
        annotations.add(underline.clone());
        self.save_annotations(project_slug, dom_slug, &annotations)?;
        Ok(underline)
    }

    /// Scans chapter Markdown files for references to `underline_id`.
    /// Returns `(chapter_rel_path, count)` pairs for chapters with at least one link.
    pub fn find_underline_references(
        &self,
        project_slug: &str,
        dom_slug: &str,
        underline_id: &str,
    ) -> Result<Vec<(String, usize)>> {
        let dom = self.load_dom(project_slug, dom_slug)?;
        let quote = self
            .load_annotations(project_slug, dom_slug)
            .ok()
            .and_then(|anns| anns.find(underline_id).map(|u| u.quote.clone()));
        let mut refs = Vec::new();
        for rel_path in &dom.chapters {
            let path = self.chapter_path(project_slug, dom_slug, rel_path);
            if !path.exists() {
                continue;
            }
            let content = fs::read_to_string(&path)?;
            let mut count = extract_underline_links(&content)
                .into_iter()
                .filter(|link| link.underline_id == underline_id)
                .count();
            if count == 0
                && let Some(ref q) = quote
            {
                count = count_underline_quote_refs(&content, q);
            }
            if count > 0 {
                refs.push((rel_path.clone(), count));
            }
        }
        Ok(refs)
    }

    /// Deletes an underline from `annotations.json`. If `strip_references` is true, also removes
    /// matching legacy `copinote://ul/<id>` lines or quote blockquotes from chapters in the DOM.
    pub fn delete_underline(
        &self,
        project_slug: &str,
        dom_slug: &str,
        underline_id: &str,
        strip_references: bool,
    ) -> Result<(Underline, usize)> {
        let mut annotations = self.load_annotations(project_slug, dom_slug)?;
        let removed = annotations
            .remove(underline_id)
            .ok_or_else(|| StorageError::UnderlineNotFound(underline_id.to_owned()))?;
        self.save_annotations(project_slug, dom_slug, &annotations)?;

        let mut stripped_lines = 0;
        if strip_references {
            let dom = self.load_dom(project_slug, dom_slug)?;
            for rel_path in &dom.chapters {
                let path = self.chapter_path(project_slug, dom_slug, rel_path);
                if !path.exists() {
                    continue;
                }
                let content = fs::read_to_string(&path)?;
                let (updated, count) = remove_underline_references(&content, underline_id);
                if count > 0 {
                    fs::atomic_write_string(&path, &updated)?;
                    stripped_lines += count;
                } else if !removed.quote.trim().is_empty() {
                    let (updated, q_count) = remove_underline_quote(&content, &removed.quote);
                    if q_count > 0 {
                        fs::atomic_write_string(&path, &updated)?;
                        stripped_lines += q_count;
                    }
                }
            }
        }

        Ok((removed, stripped_lines))
    }
}
