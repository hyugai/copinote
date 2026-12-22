use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use serde::{Deserialize, Serialize};

use crate::config::PROJECTS_DIR_NAME;
use crate::remote::{RemoteStorage, SYNC_STATE_FILE_NAME, SyncStatus, should_sync_rel_path};
use crate::storage::fs as storage_fs;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEntry {
    pub remote_id: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_time: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStateFile {
    #[serde(default)]
    pub entries: BTreeMap<String, SyncEntry>,
}

impl SyncStateFile {
    pub fn load(storage_root: &Path) -> Self {
        let path = storage_root.join(SYNC_STATE_FILE_NAME);
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, storage_root: &Path) -> Result<(), String> {
        let path = storage_root.join(SYNC_STATE_FILE_NAME);
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        storage_fs::atomic_write_string(&path, &json).map_err(|e| e.to_string())
    }

    pub fn delete(storage_root: &Path) -> Result<(), String> {
        let path = storage_root.join(SYNC_STATE_FILE_NAME);
        if path.exists() {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSummary {
    pub pushed: usize,
    pub pulled: usize,
    pub deleted_remote: usize,
    pub conflicts: usize,
}

fn collect_local_files(storage_root: &Path) -> BTreeMap<String, (PathBuf, String)> {
    let mut out = BTreeMap::new();
    let projects_dir = storage_root.join(PROJECTS_DIR_NAME);
    if !projects_dir.exists() {
        return out;
    }
    walk_dir(storage_root, &projects_dir, &mut out);
    out
}

fn walk_dir(root: &Path, dir: &Path, out: &mut BTreeMap<String, (PathBuf, String)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some(".cache") {
                continue;
            }
            walk_dir(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_str = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if should_sync_rel_path(&rel_str)
                && let Ok(hash) = storage_fs::sha256_file(&path)
            {
                out.insert(rel_str, (path, hash));
            }
        }
    }
}

fn conflict_backup_path(local_path: &Path) -> PathBuf {
    let stem = local_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let ext = local_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("md");
    local_path.with_file_name(format!("{stem}.conflict.{ext}"))
}

/// Runs one bidirectional reconciliation pass between `storage_root` and `remote`.
/// On conflict where both local and remote changed since the last sync, saves a `.conflict.<ext>`
/// backup of the local file before pulling remote (for Markdown files).
pub fn reconcile_once(
    storage_root: &Path,
    remote: &dyn RemoteStorage,
) -> Result<SyncSummary, String> {
    if !remote.is_authenticated() {
        return Err("not signed in to Google Drive".to_owned());
    }

    let mut state = SyncStateFile::load(storage_root);
    let local_files = collect_local_files(storage_root);
    let remote_list = remote.list_files()?;
    let mut remote_files = BTreeMap::new();
    for meta in remote_list {
        if should_sync_rel_path(&meta.rel_path) {
            remote_files.insert(meta.rel_path.clone(), meta);
        }
    }

    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    all_paths.extend(local_files.keys().cloned());
    all_paths.extend(remote_files.keys().cloned());
    all_paths.extend(state.entries.keys().cloned());

    let mut summary = SyncSummary::default();

    for rel in all_paths {
        let local = local_files.get(&rel);
        let rem = remote_files.get(&rel);
        let prev = state.entries.get(&rel).cloned();

        match (local, rem) {
            (Some((local_path, local_sha)), None) => {
                let uploaded = remote.upload_file(&rel, local_path)?;
                state.entries.insert(
                    rel,
                    SyncEntry {
                        remote_id: uploaded.id,
                        sha256: local_sha.clone(),
                        modified_time: uploaded.modified_time,
                    },
                );
                summary.pushed += 1;
            }
            (None, Some(meta)) => {
                if prev.is_some() {
                    // File was previously synced and deleted locally -> propagate delete.
                    remote.delete_file(&meta.id)?;
                    state.entries.remove(&rel);
                    summary.deleted_remote += 1;
                } else {
                    let dst = storage_root.join(&rel);
                    remote.download_file(&meta.id, &dst)?;
                    let sha = storage_fs::sha256_file(&dst).unwrap_or_default();
                    state.entries.insert(
                        rel,
                        SyncEntry {
                            remote_id: meta.id.clone(),
                            sha256: sha,
                            modified_time: meta.modified_time.clone(),
                        },
                    );
                    summary.pulled += 1;
                }
            }
            (Some((local_path, local_sha)), Some(meta)) => {
                let remote_sha = meta.sha256.as_deref();
                if remote_sha == Some(local_sha.as_str()) {
                    state.entries.insert(
                        rel,
                        SyncEntry {
                            remote_id: meta.id.clone(),
                            sha256: local_sha.clone(),
                            modified_time: meta.modified_time.clone(),
                        },
                    );
                    continue;
                }

                let local_changed = prev
                    .as_ref()
                    .is_some_and(|p| p.sha256 != *local_sha);
                let remote_changed = prev
                    .as_ref()
                    .is_some_and(|p| remote_sha.is_some_and(|rs| rs != p.sha256));

                if local_changed && remote_changed {
                    if rel.ends_with(".md") {
                        let backup = conflict_backup_path(local_path);
                        let _ = fs::copy(local_path, &backup);
                    }
                    remote.download_file(&meta.id, local_path)?;
                    let sha = storage_fs::sha256_file(local_path).unwrap_or_default();
                    state.entries.insert(
                        rel,
                        SyncEntry {
                            remote_id: meta.id.clone(),
                            sha256: sha,
                            modified_time: meta.modified_time.clone(),
                        },
                    );
                    summary.conflicts += 1;
                    summary.pulled += 1;
                } else if local_changed || prev.is_none() {
                    let uploaded = remote.upload_file(&rel, local_path)?;
                    state.entries.insert(
                        rel,
                        SyncEntry {
                            remote_id: uploaded.id,
                            sha256: local_sha.clone(),
                            modified_time: uploaded.modified_time,
                        },
                    );
                    summary.pushed += 1;
                } else if remote_changed {
                    remote.download_file(&meta.id, local_path)?;
                    let sha = storage_fs::sha256_file(local_path).unwrap_or_default();
                    state.entries.insert(
                        rel,
                        SyncEntry {
                            remote_id: meta.id.clone(),
                            sha256: sha,
                            modified_time: meta.modified_time.clone(),
                        },
                    );
                    summary.pulled += 1;
                }
            }
            (None, None) => {
                state.entries.remove(&rel);
            }
        }
    }

    state.save(storage_root)?;
    Ok(summary)
}

enum SyncJob {
    Reconcile,
    Shutdown,
}

/// Non-blocking single-thread background worker for implicit auto-sync.
/// Never blocks the TUI; failures quietly fall back to local storage.
pub struct AutoSyncWorker {
    tx: mpsc::Sender<SyncJob>,
    pub rx: mpsc::Receiver<SyncStatus>,
}

impl Drop for AutoSyncWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(SyncJob::Shutdown);
    }
}

impl AutoSyncWorker {
    pub fn spawn(storage_root: PathBuf, remote: Arc<dyn RemoteStorage>) -> Self {
        let (tx, job_rx) = mpsc::channel::<SyncJob>();
        let (status_tx, rx) = mpsc::channel::<SyncStatus>();

        std::thread::spawn(move || {
            while let Ok(job) = job_rx.recv() {
                if matches!(job, SyncJob::Shutdown) {
                    break;
                }
                // Coalesce queued reconcile requests into a single pass.
                while let Ok(next) = job_rx.try_recv() {
                    if matches!(next, SyncJob::Shutdown) {
                        return;
                    }
                }

                if !remote.is_authenticated() {
                    let _ = status_tx.send(SyncStatus::Unauthenticated);
                    continue;
                }
                let _ = status_tx.send(SyncStatus::Syncing);
                match reconcile_once(&storage_root, remote.as_ref()) {
                    Ok(_) => {
                        let _ = status_tx.send(SyncStatus::Synced);
                    }
                    Err(_) => {
                        let _ = status_tx.send(SyncStatus::Offline);
                    }
                }
            }
        });

        Self { tx, rx }
    }

    pub fn trigger(&self) {
        let _ = self.tx.send(SyncJob::Reconcile);
    }
}
