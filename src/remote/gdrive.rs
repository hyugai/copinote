use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;

use crate::remote::oauth::{GDriveCredentials, StoredToken, load_token, refresh_access_token};
use crate::remote::{RemoteFileMeta, RemoteStorage};
use crate::storage::fs as storage_fs;

const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";
const DRIVE_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";
const ROOT_FOLDER_NAME: &str = "copinote";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const DESCRIPTION_PATH_PREFIX: &str = "copinote:";
const MAX_RATE_LIMIT_RETRIES: usize = 3;

/// Formats a `ureq::Error` including the HTTP response body when available so Google Drive's
/// exact error reason (`appProperties`, `userRateLimitExceeded`, `storageQuotaExceeded`, etc.)
/// is never swallowed.
pub fn format_ureq_error(err: ureq::Error) -> (Option<u16>, String) {
    match err {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            let trimmed = body.trim();
            if trimmed.is_empty() {
                (Some(code), format!("status code {code}"))
            } else {
                (Some(code), format!("status code {code}: {trimmed}"))
            }
        }
        other => (None, other.to_string()),
    }
}

pub fn is_retryable_drive_error(status: Option<u16>, message: &str) -> bool {
    match status {
        Some(429 | 500 | 502 | 503 | 504) => true,
        Some(403) => {
            message.contains("rateLimitExceeded") || message.contains("userRateLimitExceeded")
        }
        _ => false,
    }
}

/// Encodes a relative storage path into Google Drive's `description` field (no 124-byte cap).
pub fn encode_description_path(rel_path: &str) -> String {
    format!("{DESCRIPTION_PATH_PREFIX}{rel_path}")
}

/// Extracts `rel_path` from `description` (`copinote:<path>`), falling back to legacy
/// `appProperties.copinote_path` for files uploaded before the migration.
pub fn decode_rel_path(file_json: &serde_json::Value) -> Option<String> {
    if let Some(desc) = file_json["description"].as_str()
        && let Some(path) = desc.strip_prefix(DESCRIPTION_PATH_PREFIX)
        && !path.is_empty()
    {
        return Some(path.to_owned());
    }
    file_json["appProperties"]["copinote_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn with_retry<T, F>(label: &str, mut op: F) -> Result<T, String>
where
    F: FnMut() -> Result<T, ureq::Error>,
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) => {
                let (code, detail) = format_ureq_error(err);
                if attempt < MAX_RATE_LIMIT_RETRIES && is_retryable_drive_error(code, &detail) {
                    let delay_ms = 250u64 << attempt;
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    attempt += 1;
                    continue;
                }
                return Err(format!("{label}: {detail}"));
            }
        }
    }
}

/// Google Drive REST API v3 client using the least-privilege `drive.file` scope.
/// Stores all synced files inside a single `copinote/` folder with `description: "copinote:<path>"`
/// preserving arbitrarily long relative paths (`projects/<slug>/...`) and
/// `appProperties.copinote_sha256` (79 bytes total, well under Drive's 124-byte limit).
pub struct GoogleDriveClient {
    storage_root: PathBuf,
    creds: GDriveCredentials,
    token: Mutex<StoredToken>,
    root_folder_id: Mutex<Option<String>>,
    id_cache: Mutex<HashMap<String, String>>,
}

impl GoogleDriveClient {
    pub fn from_storage_root(storage_root: impl AsRef<Path>) -> Option<Self> {
        let root = storage_root.as_ref().to_path_buf();
        let creds = GDriveCredentials::load(&root)?;
        let token = load_token(&root)?;
        Some(Self {
            storage_root: root,
            creds,
            token: Mutex::new(token),
            root_folder_id: Mutex::new(None),
            id_cache: Mutex::new(HashMap::new()),
        })
    }

    fn access_token(&self) -> Result<String, String> {
        let mut guard = self.token.lock().map_err(|_| "token lock poisoned")?;
        if guard.is_expired() {
            let fresh = refresh_access_token(&self.storage_root, &self.creds, &guard)?;
            *guard = fresh;
        }
        Ok(guard.access_token.clone())
    }

    fn ensure_root_folder(&self) -> Result<String, String> {
        let mut guard = self
            .root_folder_id
            .lock()
            .map_err(|_| "folder lock poisoned")?;
        if let Some(id) = guard.as_ref() {
            return Ok(id.clone());
        }

        let token = self.access_token()?;
        let query = format!(
            "name = '{ROOT_FOLDER_NAME}' and mimeType = '{FOLDER_MIME}' and trashed = false"
        );
        let url = format!(
            "{DRIVE_API_BASE}/files?q={}&fields=files(id,name)&pageSize=1",
            crate::remote::oauth::percent_encode(&query)
        );
        let resp = with_retry("Drive folder query failed", || {
            ureq::get(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .call()
        })?;
        let json: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
        if let Some(id) = json["files"][0]["id"].as_str() {
            *guard = Some(id.to_owned());
            return Ok(id.to_owned());
        }

        let create_resp = with_retry("Drive root folder creation failed", || {
            ureq::post(&format!("{DRIVE_API_BASE}/files?fields=id"))
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(json!({
                    "name": ROOT_FOLDER_NAME,
                    "mimeType": FOLDER_MIME,
                }))
        })?;
        let created: serde_json::Value = create_resp.into_json().map_err(|e| e.to_string())?;
        let id = created["id"]
            .as_str()
            .ok_or_else(|| "missing id in Drive folder create response".to_owned())?
            .to_owned();
        *guard = Some(id.clone());
        Ok(id)
    }

    fn cached_file_id(&self, rel_path: &str) -> Option<String> {
        self.id_cache.lock().ok()?.get(rel_path).cloned()
    }

    fn cache_file_id(&self, rel_path: &str, id: &str) {
        if let Ok(mut cache) = self.id_cache.lock() {
            cache.insert(rel_path.to_owned(), id.to_owned());
        }
    }

    fn remove_cached_id(&self, file_id: &str) {
        if let Ok(mut cache) = self.id_cache.lock() {
            cache.retain(|_, v| v != file_id);
        }
    }
}

impl RemoteStorage for GoogleDriveClient {
    fn is_authenticated(&self) -> bool {
        self.token
            .lock()
            .map(|t| !t.access_token.is_empty())
            .unwrap_or(false)
    }

    fn list_files(&self) -> Result<Vec<RemoteFileMeta>, String> {
        let root_id = self.ensure_root_folder()?;
        let token = self.access_token()?;
        let query =
            format!("'{root_id}' in parents and trashed = false and mimeType != '{FOLDER_MIME}'");
        let url = format!(
            "{DRIVE_API_BASE}/files?q={}&fields=files(id,modifiedTime,description,appProperties)&pageSize=1000",
            crate::remote::oauth::percent_encode(&query)
        );
        let resp = with_retry("Drive list failed", || {
            ureq::get(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .call()
        })?;
        let json: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        let mut new_cache = HashMap::new();
        if let Some(files) = json["files"].as_array() {
            for f in files {
                let (Some(id), Some(rel_path)) = (f["id"].as_str(), decode_rel_path(f)) else {
                    continue;
                };
                new_cache.insert(rel_path.clone(), id.to_owned());
                out.push(RemoteFileMeta {
                    id: id.to_owned(),
                    rel_path,
                    modified_time: f["modifiedTime"].as_str().map(str::to_owned),
                    sha256: f["appProperties"]["copinote_sha256"]
                        .as_str()
                        .map(str::to_owned),
                });
            }
        }
        if let Ok(mut cache) = self.id_cache.lock() {
            *cache = new_cache;
        }
        Ok(out)
    }

    fn upload_file(&self, rel_path: &str, local_path: &Path) -> Result<RemoteFileMeta, String> {
        let root_id = self.ensure_root_folder()?;
        let token = self.access_token()?;
        let bytes = fs::read(local_path).map_err(|e| e.to_string())?;
        let sha256 = storage_fs::sha256_file(local_path).map_err(|e| e.to_string())?;
        let existing_id = self.cached_file_id(rel_path);
        let display_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
        let description = encode_description_path(rel_path);

        let metadata = if existing_id.is_some() {
            json!({
                "name": display_name,
                "description": description,
                "appProperties": {
                    "copinote_sha256": sha256,
                }
            })
        } else {
            json!({
                "name": display_name,
                "parents": [root_id],
                "description": description,
                "appProperties": {
                    "copinote_sha256": sha256,
                }
            })
        };

        let boundary = format!("copinote_{}", uuid::Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(bytes.len() + 512);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n",
                metadata
            )
            .as_bytes(),
        );
        body.extend_from_slice(&bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let content_type = format!("multipart/related; boundary={boundary}");
        let label = format!("Drive upload failed for {rel_path}");
        let resp = with_retry(&label, || {
            if let Some(id) = existing_id.as_deref() {
                ureq::patch(&format!(
                    "{DRIVE_UPLOAD_BASE}/files/{id}?uploadType=multipart&fields=id,modifiedTime"
                ))
                .set("Authorization", &format!("Bearer {token}"))
                .set("Content-Type", &content_type)
                .send_bytes(&body)
            } else {
                ureq::post(&format!(
                    "{DRIVE_UPLOAD_BASE}/files?uploadType=multipart&fields=id,modifiedTime"
                ))
                .set("Authorization", &format!("Bearer {token}"))
                .set("Content-Type", &content_type)
                .send_bytes(&body)
            }
        })?;

        let json: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
        let id = json["id"]
            .as_str()
            .ok_or_else(|| "missing id in Drive upload response".to_owned())?
            .to_owned();
        self.cache_file_id(rel_path, &id);
        Ok(RemoteFileMeta {
            id,
            rel_path: rel_path.to_owned(),
            modified_time: json["modifiedTime"].as_str().map(str::to_owned),
            sha256: Some(sha256),
        })
    }

    fn download_file(&self, file_id: &str, dst_path: &Path) -> Result<(), String> {
        let token = self.access_token()?;
        let url = format!("{DRIVE_API_BASE}/files/{file_id}?alt=media");
        let resp = with_retry("Drive download failed", || {
            ureq::get(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .call()
        })?;
        let mut bytes = Vec::new();
        resp.into_reader()
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        storage_fs::atomic_write_bytes(dst_path, &bytes).map_err(|e| e.to_string())
    }

    fn delete_file(&self, file_id: &str) -> Result<(), String> {
        let token = self.access_token()?;
        let url = format!("{DRIVE_API_BASE}/files/{file_id}");
        with_retry("Drive delete failed", || {
            ureq::delete(&url)
                .set("Authorization", &format!("Bearer {token}"))
                .call()
        })?;
        self.remove_cached_id(file_id);
        Ok(())
    }
}
