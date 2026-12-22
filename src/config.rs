use std::path::{Path, PathBuf};

pub const STORAGE_DIR_NAME: &str = ".copinote";
pub const PROJECTS_DIR_NAME: &str = "projects";
pub const NOTES_DIR_NAME: &str = "notes";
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

    /// Resolves the runtime storage root from environment variables:
    /// `XDG_HOME/copinote` -> `XDG_DATA_HOME/copinote` -> `$HOME/.local/share/copinote`,
    /// falling back to `discover_from(fallback_cwd)` if none are set.
    pub fn from_xdg(fallback_cwd: impl AsRef<Path>) -> Self {
        Self::from_env_values(
            std::env::var_os("XDG_HOME").map(PathBuf::from).as_deref(),
            std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).as_deref(),
            std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            fallback_cwd,
        )
    }

    /// Pure helper for resolving XDG storage root from explicit env values (easy to unit test).
    pub fn from_env_values(
        xdg_home: Option<&Path>,
        xdg_data_home: Option<&Path>,
        home: Option<&Path>,
        fallback_cwd: impl AsRef<Path>,
    ) -> Self {
        fn non_empty<'a>(opt: Option<&'a Path>) -> Option<&'a Path> {
            opt.filter(|p| !p.as_os_str().is_empty())
        }
        if let Some(dir) = non_empty(xdg_home) {
            return Self::new(dir.join("copinote"));
        }
        if let Some(dir) = non_empty(xdg_data_home) {
            return Self::new(dir.join("copinote"));
        }
        if let Some(dir) = non_empty(home) {
            return Self::new(dir.join(".local").join("share").join("copinote"));
        }
        Self::discover_from(fallback_cwd)
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.storage_root.join(PROJECTS_DIR_NAME)
    }
}
