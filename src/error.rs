use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("name cannot be empty")]
    EmptyName,
    #[error("invalid slug derived from {0:?}")]
    InvalidSlug(String),
    #[error("invalid coordinate value {value} (expected finite number in 0.0..=1.0)")]
    InvalidCoordinate { value: f64 },
    #[error("invalid rectangle: x0={x0}, y0={y0}, x1={x1}, y1={y1}")]
    InvalidRect { x0: f64, y0: f64, x1: f64, y1: f64 },
    #[error("page number must be >= 1, got {0}")]
    InvalidPage(usize),
}

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("TOML serialization error: {0}")]
    TomlSerialize(#[from] toml::ser::Error),
    #[error("TOML deserialization error at {path}: {source}")]
    TomlDeserialize {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("JSON error at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("project not found: {0}")]
    ProjectNotFound(String),
    #[error("project already exists: {0}")]
    ProjectAlreadyExists(String),
    #[error("DOM not found: {project}/{dom}")]
    DomNotFound { project: String, dom: String },
    #[error("DOM already exists: {project}/{dom}")]
    DomAlreadyExists { project: String, dom: String },
    #[error("chapter not found: {project}/{dom}/{chapter}")]
    ChapterNotFound {
        project: String,
        dom: String,
        chapter: String,
    },
    #[error("note not found: {project}/{note}")]
    NoteNotFound { project: String, note: String },
    #[error("note already exists: {project}/{note}")]
    NoteAlreadyExists { project: String, note: String },
    #[error("underline not found: {0}")]
    UnderlineNotFound(String),
    #[error("source PDF not found: {0}")]
    SourcePdfNotFound(PathBuf),
    #[error("invalid PDF path (expected .pdf file): {0}")]
    InvalidPdfPath(PathBuf),
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
}

#[derive(Debug, Error)]
pub enum PdfError {
    #[error("required Poppler tool not found in PATH: {0}")]
    ToolMissing(&'static str),
    #[error("command `{tool}` failed (status {status}): {stderr}")]
    CommandFailed {
        tool: &'static str,
        status: String,
        stderr: String,
    },
    #[error("failed to execute `{tool}`: {source}")]
    CommandIo {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid page count in pdfinfo output")]
    InvalidPageCount,
    #[error("invalid page number {page} (document has {page_count} pages)")]
    PageOutOfRange { page: usize, page_count: usize },
    #[error("failed to parse bbox XML: {0}")]
    XmlParse(String),
    #[error("image error at {path}: {message}")]
    Image { path: PathBuf, message: String },
    #[error("cache I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cache JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Pdf(#[from] PdfError),
}

pub type Result<T> = std::result::Result<T, StorageError>;
