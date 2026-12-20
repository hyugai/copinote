use std::path::{Path, PathBuf};

pub const STORAGE_DIR_NAME: &str = ".copinote";
pub const PROJECTS_DIR_NAME: &str = "projects";
pub const DOMS_DIR_NAME: &str = "doms";
pub const CHAPTERS_DIR_NAME: &str = "chapters";
pub const CACHE_DIR_NAME: &str = ".cache";
pub const PROJECT_MANIFEST_FILE: &str = "project.toml";
pub const DOM_MANIFEST_FILE: &str = "dom.toml";
pub const ANNOTATIONS_FILE: &str = "annotations.json";
pub const DEFAULT_PDF_FILE: &str = "document.pdf";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub storage_root: PathBuf,
}

impl Config {
    pub fn new(storage_root: impl Into<PathBuf>) -> Self {
        Self {
            storage_root: storage_root.into(),
        }
    }

    /// Returns the testing/development storage root at `<repo_root>/.copinote/`.
    pub fn for_repo_root(repo_root: impl AsRef<Path>) -> Self {
        Self {
            storage_root: repo_root.as_ref().join(STORAGE_DIR_NAME),
        }
    }

    /// Discovers the repository root by walking upward from `start_dir` for `.git` or `Cargo.toml`.
    /// Falls back to `start_dir/.copinote/` if no marker is found.
    pub fn discover_from(start_dir: impl AsRef<Path>) -> Self {
        let start = start_dir.as_ref();
        let repo_root = start
            .ancestors()
            .find(|dir| dir.join(".git").exists() || dir.join("Cargo.toml").exists())
            .unwrap_or(start);
        Self::for_repo_root(repo_root)
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.storage_root.join(PROJECTS_DIR_NAME)
    }
}
