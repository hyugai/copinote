pub mod gdrive;
pub mod oauth;
pub mod sync;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const TOKEN_FILE_NAME: &str = "gdrive_token.json";
pub const SYNC_STATE_FILE_NAME: &str = ".sync_state.json";
pub const CONFIG_FILE_NAME: &str = "config.toml";
pub const GDRIVE_SCOPE_FILE: &str = "https://www.googleapis.com/auth/drive.file";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFileMeta {
    pub id: String,
    /// Path relative to the storage root (e.g., `projects/notes/notes/overview.md`).
    pub rel_path: String,
    pub modified_time: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Unauthenticated,
    Offline,
    Syncing,
    Synced,
}

/// Pluggable remote storage backend (Google Drive REST API v3; mockable in tests).
pub trait RemoteStorage: Send + Sync {
    fn is_authenticated(&self) -> bool;
    fn list_files(&self) -> Result<Vec<RemoteFileMeta>, String>;
    fn upload_file(&self, rel_path: &str, local_path: &Path) -> Result<RemoteFileMeta, String>;
    fn download_file(&self, file_id: &str, dst_path: &Path) -> Result<(), String>;
    fn delete_file(&self, file_id: &str) -> Result<(), String>;
}

/// Returns true for paths under `projects/` that should sync to Google Drive (excludes `.cache/`).
pub fn should_sync_rel_path(rel_path: &str) -> bool {
    if !rel_path.starts_with("projects/") {
        return false;
    }
    !rel_path
        .split('/')
        .any(|segment| segment == ".cache" || segment.is_empty())
}
