use crate::config::NOTES_DIR_NAME;
use crate::domain::slugify;
use crate::error::DomainError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Relative path inside the project directory (e.g., `notes/overview.md` or `notes/overview/details.md`).
    pub rel_path: String,
    pub title: String,
    pub content: String,
    pub children: Vec<Note>,
}

impl Note {
    pub fn new(parent_rel_path: Option<&str>, title: impl Into<String>) -> Result<Self, DomainError> {
        let title = title.into();
        let trimmed = title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let rel_path = match parent_rel_path {
            Some(parent) => format!("{}/{slug}.md", note_child_dir_rel(parent)),
            None => format!("{NOTES_DIR_NAME}/{slug}.md"),
        };
        let content = format!("# {trimmed}\n\n");

        Ok(Self {
            rel_path,
            title: trimmed,
            content,
            children: Vec::new(),
        })
    }

    pub fn display_name(&self) -> &str {
        self.rel_path.rsplit('/').next().unwrap_or(&self.rel_path)
    }
}

/// Returns the relative directory holding child notes for `note_rel_path`.
/// Example: `notes/overview.md` -> `notes/overview`.
pub fn note_child_dir_rel(note_rel_path: &str) -> &str {
    note_rel_path
        .strip_suffix(".md")
        .unwrap_or(note_rel_path)
}

/// Extracts a human-readable title from a note's Markdown heading, falling back to its filename stem.
pub fn derive_note_title(rel_path: &str, content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("# ") {
            let h = heading.trim();
            if !h.is_empty() {
                return h.to_owned();
            }
        }
    }
    let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
    file.strip_suffix(".md").unwrap_or(file).to_owned()
}
