use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use copinote::app::App;
use copinote::command::handlers::execute_raw;
use copinote::config::Config;
use copinote::remote::oauth::{
    PkcePair, StoredToken, build_auth_url, delete_token, load_token, save_token, token_path,
};
use copinote::remote::sync::reconcile_once;
use copinote::remote::{GDRIVE_SCOPE_FILE, RemoteFileMeta, RemoteStorage, SyncStatus, should_sync_rel_path};
use copinote::storage::Repository;
use copinote::storage::fs as storage_fs;
use tempfile::TempDir;

#[derive(Default)]
struct MockDriveInner {
    authenticated: bool,
    offline: bool,
    files: BTreeMap<String, (RemoteFileMeta, Vec<u8>)>,
    next_id: usize,
}

#[derive(Clone, Default)]
struct MockDrive {
    inner: Arc<Mutex<MockDriveInner>>,
}

impl MockDrive {
    fn new(authenticated: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(MockDriveInner {
                authenticated,
                offline: false,
                files: BTreeMap::new(),
                next_id: 1,
            })),
        }
    }

    fn set_offline(&self, offline: bool) {
        self.inner.lock().unwrap().offline = offline;
    }

    fn put_remote(&self, rel_path: &str, bytes: &[u8]) {
        let mut g = self.inner.lock().unwrap();
        let id = g
            .files
            .get(rel_path)
            .map(|(m, _)| m.id.clone())
            .unwrap_or_else(|| {
                let id = format!("drv_{}", g.next_id);
                g.next_id += 1;
                id
            });
        use sha2::{Digest, Sha256};
        let sha = hex::encode(Sha256::digest(bytes));
        g.files.insert(
            rel_path.to_owned(),
            (
                RemoteFileMeta {
                    id,
                    rel_path: rel_path.to_owned(),
                    modified_time: Some("2026-12-22T05:00:00Z".into()),
                    sha256: Some(sha),
                },
                bytes.to_vec(),
            ),
        );
    }

    fn remote_paths(&self) -> Vec<String> {
        self.inner.lock().unwrap().files.keys().cloned().collect()
    }
}

impl RemoteStorage for MockDrive {
    fn is_authenticated(&self) -> bool {
        self.inner.lock().unwrap().authenticated
    }

    fn list_files(&self) -> Result<Vec<RemoteFileMeta>, String> {
        let g = self.inner.lock().unwrap();
        if g.offline {
            return Err("network unreachable".into());
        }
        Ok(g.files.values().map(|(m, _)| m.clone()).collect())
    }

    fn upload_file(&self, rel_path: &str, local_path: &Path) -> Result<RemoteFileMeta, String> {
        let mut g = self.inner.lock().unwrap();
        if g.offline {
            return Err("network unreachable".into());
        }
        let bytes = fs::read(local_path).map_err(|e| e.to_string())?;
        let sha = storage_fs::sha256_file(local_path).map_err(|e| e.to_string())?;
        let id = g
            .files
            .get(rel_path)
            .map(|(m, _)| m.id.clone())
            .unwrap_or_else(|| {
                let id = format!("drv_{}", g.next_id);
                g.next_id += 1;
                id
            });
        let meta = RemoteFileMeta {
            id,
            rel_path: rel_path.to_owned(),
            modified_time: Some("2026-12-22T05:00:01Z".into()),
            sha256: Some(sha),
        };
        g.files.insert(rel_path.to_owned(), (meta.clone(), bytes));
        Ok(meta)
    }

    fn download_file(&self, file_id: &str, dst_path: &Path) -> Result<(), String> {
        let g = self.inner.lock().unwrap();
        if g.offline {
            return Err("network unreachable".into());
        }
        let (_, bytes) = g
            .files
            .values()
            .find(|(m, _)| m.id == file_id)
            .ok_or_else(|| "remote file not found".to_owned())?;
        storage_fs::atomic_write_bytes(dst_path, bytes).map_err(|e| e.to_string())
    }

    fn delete_file(&self, file_id: &str) -> Result<(), String> {
        let mut g = self.inner.lock().unwrap();
        if g.offline {
            return Err("network unreachable".into());
        }
        let key = g
            .files
            .iter()
            .find(|(_, (m, _))| m.id == file_id)
            .map(|(k, _)| k.clone())
            .ok_or_else(|| "remote file not found".to_owned())?;
        g.files.remove(&key);
        Ok(())
    }
}

#[test]
fn pkce_auth_url_and_token_permissions() {
    let pkce = PkcePair::generate();
    assert!(!pkce.verifier.is_empty());
    assert!(!pkce.challenge.is_empty());
    assert_eq!(PkcePair::from_verifier(pkce.verifier.clone()).challenge, pkce.challenge);

    let url = build_auth_url(
        "test-client.apps.googleusercontent.com",
        "http://127.0.0.1:4321/callback",
        &pkce.challenge,
        "csrf123",
    );
    assert!(url.contains("code_challenge_method=S256"));
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("drive.file"));
    assert_eq!(GDRIVE_SCOPE_FILE, "https://www.googleapis.com/auth/drive.file");

    let dir = TempDir::new().unwrap();
    let token = StoredToken {
        access_token: "acc".into(),
        refresh_token: Some("ref".into()),
        expires_at_epoch_secs: u64::MAX / 2,
    };
    save_token(dir.path(), &token).unwrap();
    assert_eq!(load_token(dir.path()), Some(token));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(token_path(dir.path()))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    delete_token(dir.path()).unwrap();
    assert!(load_token(dir.path()).is_none());
}

#[test]
fn prompt_and_save_credentials_preserves_config_and_permissions() {
    use copinote::remote::oauth::{prompt_credentials_from, save_credentials};
    use std::io::Cursor;

    // Empty client_id is rejected.
    let mut bad_in = Cursor::new(b"\n");
    let mut out = Vec::new();
    assert!(prompt_credentials_from(&mut bad_in, &mut out).is_err());

    // Valid id with optional secret omitted.
    let mut no_secret_in = Cursor::new(b"my-client-id.apps.googleusercontent.com\n\n");
    out.clear();
    let creds = prompt_credentials_from(&mut no_secret_in, &mut out).unwrap();
    assert_eq!(creds.client_id, "my-client-id.apps.googleusercontent.com");
    assert!(creds.client_secret.is_none());

    // Saving preserves unrelated keys in config.toml and uses 0600 permissions.
    let dir = TempDir::new().unwrap();
    let cfg_path = dir.path().join("config.toml");
    fs::write(&cfg_path, "theme = \"dark\"\n").unwrap();
    let with_secret = copinote::remote::oauth::GDriveCredentials {
        client_id: "id-123".into(),
        client_secret: Some("sec-456".into()),
    };
    save_credentials(dir.path(), &with_secret).unwrap();

    let saved = fs::read_to_string(&cfg_path).unwrap();
    assert!(saved.contains("theme = \"dark\""));
    assert!(saved.contains("client_id = \"id-123\""));
    assert!(saved.contains("client_secret = \"sec-456\""));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn reconcile_skips_cache_pushes_pulls_deletes_and_handles_conflict() {
    assert!(should_sync_rel_path("projects/p1/notes/a.md"));
    assert!(!should_sync_rel_path("projects/p1/doms/d1/.cache/page-1-200.png"));
    assert!(!should_sync_rel_path("gdrive_token.json"));

    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let proj = repo.create_project("Alpha", "").unwrap();
    let note = repo.create_note(&proj.slug, None, "Summary").unwrap();

    // Place a cached PNG that must NEVER be pushed to Drive.
    let cache_png = dir.path().join(".copinote/projects/alpha/doms/d1/.cache/p1.png");
    fs::create_dir_all(cache_png.parent().unwrap()).unwrap();
    fs::write(&cache_png, b"png-bytes").unwrap();

    let drive = MockDrive::new(true);
    let root = repo.config().storage_root.clone();

    // 1) Initial push uploads project.toml + note, skips .cache/.
    let s1 = reconcile_once(&root, &drive).unwrap();
    assert_eq!(s1.pushed, 2);
    assert!(drive.remote_paths().iter().all(|p| !p.contains(".cache")));

    // 2) Divergent edit on both local and remote creates `.conflict.md` backup.
    let note_abs = repo.note_path(&proj.slug, &note.rel_path);
    fs::write(&note_abs, "# Summary\nlocal edit\n").unwrap();
    drive.put_remote("projects/alpha/notes/summary.md", b"# Summary\nremote edit\n");
    let s2 = reconcile_once(&root, &drive).unwrap();
    assert_eq!(s2.conflicts, 1);
    let conflict_path = note_abs.with_file_name("summary.conflict.md");
    assert!(conflict_path.exists());
    assert!(fs::read_to_string(&conflict_path).unwrap().contains("local edit"));
    assert!(fs::read_to_string(&note_abs).unwrap().contains("remote edit"));

    // 3) Local delete propagates to remote.
    repo.delete_note(&proj.slug, &note.rel_path).unwrap();
    let s3 = reconcile_once(&root, &drive).unwrap();
    assert_eq!(s3.deleted_remote, 1);
    assert!(!drive
        .remote_paths()
        .contains(&"projects/alpha/notes/summary.md".to_owned()));
}

#[test]
fn app_implicit_auto_sync_and_offline_local_fallback() {
    let dir = TempDir::new().unwrap();
    let repo = Repository::init(Config::for_repo_root(dir.path())).unwrap();
    let mut app = App::new(repo).unwrap();
    let drive = MockDrive::new(true);
    app.enable_remote_sync(Arc::new(drive.clone()));

    // Creating project + note implicitly triggers background sync.
    execute_raw(&mut app, "/project Cloud");
    execute_raw(&mut app, "/note Scratch");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        app.poll_sync_status();
        if app.sync_status == SyncStatus::Synced
            && drive
                .remote_paths()
                .contains(&"projects/cloud/notes/scratch.md".to_owned())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(drive
        .remote_paths()
        .contains(&"projects/cloud/notes/scratch.md".to_owned()));

    // When remote goes offline, local writes still succeed and status falls back to Offline.
    drive.set_offline(true);
    execute_raw(&mut app, "/note Offline Note");
    assert!(app
        .repo()
        .note_path("cloud", "notes/scratch/offline-note.md")
        .exists());

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        app.poll_sync_status();
        if app.sync_status == SyncStatus::Offline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(app.sync_status, SyncStatus::Offline);
}

#[test]
fn gdrive_long_path_description_encoding_and_retry_classification() {
    use copinote::remote::gdrive::{
        decode_rel_path, encode_description_path, is_retryable_drive_error,
    };

    let long_rel = "projects/sr-quantum/doms/quantum-computing-from-concepts-to-code/chapters/chapter-10-bernstein-vazirani-s-algorithm.md";
    assert!(long_rel.len() + "copinote_path".len() > 124);

    let desc = encode_description_path(long_rel);
    let json = serde_json::json!({ "description": desc });
    assert_eq!(decode_rel_path(&json).as_deref(), Some(long_rel));

    // Legacy appProperties fallback still decodes.
    let legacy = serde_json::json!({
        "appProperties": { "copinote_path": "projects/p/notes/a.md" }
    });
    assert_eq!(decode_rel_path(&legacy).as_deref(), Some("projects/p/notes/a.md"));

    // Retry classification distinguishes transient rate limits from permanent 403/400.
    assert!(is_retryable_drive_error(Some(429), "Too Many Requests"));
    assert!(is_retryable_drive_error(Some(403), "userRateLimitExceeded"));
    assert!(is_retryable_drive_error(Some(403), "rateLimitExceeded"));
    assert!(!is_retryable_drive_error(Some(403), "insufficientPermissions"));
    assert!(!is_retryable_drive_error(Some(400), "badRequest"));
}

#[test]
fn replace_credentials_and_logout_clears_session_and_preserves_config() {
    use copinote::remote::oauth::{
        GDriveCredentials, replace_credentials_and_logout, save_credentials,
    };

    let dir = TempDir::new().unwrap();
    let cfg_path = dir.path().join("config.toml");
    fs::write(&cfg_path, "theme = \"dark\"\n").unwrap();

    let old_creds = GDriveCredentials {
        client_id: "old-id".into(),
        client_secret: Some("old-secret".into()),
    };
    save_credentials(dir.path(), &old_creds).unwrap();
    save_token(
        dir.path(),
        &StoredToken {
            access_token: "old-access".into(),
            refresh_token: Some("old-refresh".into()),
            expires_at_epoch_secs: u64::MAX / 2,
        },
    )
    .unwrap();
    let state = copinote::remote::sync::SyncStateFile::default();
    state.save(dir.path()).unwrap();
    let sync_state_path = dir.path().join(copinote::remote::SYNC_STATE_FILE_NAME);
    assert!(sync_state_path.exists());
    assert!(load_token(dir.path()).is_some());

    let new_creds = GDriveCredentials {
        client_id: "new-id".into(),
        client_secret: Some("new-secret".into()),
    };
    replace_credentials_and_logout(dir.path(), &new_creds).unwrap();

    // Old token and sync state are cleared.
    assert!(load_token(dir.path()).is_none());
    assert!(!sync_state_path.exists());

    // New credentials replaced [gdrive] while preserving unrelated config keys and 0600 mode.
    let saved = fs::read_to_string(&cfg_path).unwrap();
    assert!(saved.contains("theme = \"dark\""));
    assert!(saved.contains("client_id = \"new-id\""));
    assert!(saved.contains("client_secret = \"new-secret\""));
    assert!(!saved.contains("old-id"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
