use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::remote::{CONFIG_FILE_NAME, GDRIVE_SCOPE_FILE, TOKEN_FILE_NAME};
use crate::storage::fs as storage_fs;

const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GDriveCredentials {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AppConfigFile {
    #[serde(default)]
    gdrive: Option<GDriveCredentials>,
}

impl GDriveCredentials {
    /// Loads OAuth client credentials from environment variables (`COPINOTE_GDRIVE_CLIENT_ID`
    /// and optional `COPINOTE_GDRIVE_CLIENT_SECRET`), falling back to `<storage_root>/config.toml`.
    pub fn load(storage_root: &Path) -> Option<Self> {
        if let Ok(id) = std::env::var("COPINOTE_GDRIVE_CLIENT_ID") {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                let secret = std::env::var("COPINOTE_GDRIVE_CLIENT_SECRET")
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                return Some(Self {
                    client_id: trimmed.to_owned(),
                    client_secret: secret,
                });
            }
        }

        let cfg_path = storage_root.join(CONFIG_FILE_NAME);
        let content = fs::read_to_string(cfg_path).ok()?;
        let parsed: AppConfigFile = toml::from_str(&content).ok()?;
        let creds = parsed.gdrive?;
        if creds.client_id.trim().is_empty() {
            None
        } else {
            Some(creds)
        }
    }
}

/// Saves `[gdrive]` OAuth credentials atomically into `<storage_root>/config.toml` with `0600`
/// permissions on Unix, preserving any other top-level keys already present.
pub fn save_credentials(storage_root: &Path, creds: &GDriveCredentials) -> Result<(), String> {
    let cfg_path = storage_root.join(CONFIG_FILE_NAME);
    let mut root_table: toml::map::Map<String, toml::Value> = fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|s| toml::from_str::<toml::Value>(&s).ok())
        .and_then(|v| match v {
            toml::Value::Table(t) => Some(t),
            _ => None,
        })
        .unwrap_or_default();

    let mut gdrive_table = toml::map::Map::new();
    gdrive_table.insert(
        "client_id".to_owned(),
        toml::Value::String(creds.client_id.clone()),
    );
    if let Some(secret) = creds.client_secret.as_deref().filter(|s| !s.is_empty()) {
        gdrive_table.insert(
            "client_secret".to_owned(),
            toml::Value::String(secret.to_owned()),
        );
    }
    root_table.insert("gdrive".to_owned(), toml::Value::Table(gdrive_table));

    let encoded =
        toml::to_string_pretty(&toml::Value::Table(root_table)).map_err(|e| e.to_string())?;
    storage_fs::atomic_write_string(&cfg_path, &encoded).map_err(|e| e.to_string())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(&cfg_path, perms).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Prompts for Google Drive OAuth credentials using the given reader/writer (testable helper).
pub fn prompt_credentials_from<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
) -> Result<GDriveCredentials, String> {
    write!(writer, "Google Drive OAuth Client ID: ").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    let mut client_id = String::new();
    reader
        .read_line(&mut client_id)
        .map_err(|e| format!("failed to read Client ID: {e}"))?;
    let client_id = client_id.trim().to_owned();
    if client_id.is_empty() {
        return Err("Google Drive OAuth Client ID cannot be empty".to_owned());
    }

    write!(
        writer,
        "Google Drive OAuth Client Secret (optional, press Enter to skip): "
    )
    .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    let mut client_secret = String::new();
    reader
        .read_line(&mut client_secret)
        .map_err(|e| format!("failed to read Client Secret: {e}"))?;
    let secret = client_secret.trim();
    let client_secret = if secret.is_empty() {
        None
    } else {
        Some(secret.to_owned())
    };

    Ok(GDriveCredentials {
        client_id,
        client_secret,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToken {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    pub expires_at_epoch_secs: u64,
}

impl StoredToken {
    pub fn is_expired(&self) -> bool {
        let now = now_epoch_secs();
        now.saturating_add(60) >= self.expires_at_epoch_secs
    }
}

pub fn token_path(storage_root: &Path) -> PathBuf {
    storage_root.join(TOKEN_FILE_NAME)
}

pub fn load_token(storage_root: &Path) -> Option<StoredToken> {
    let path = token_path(storage_root);
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

/// Persists OAuth tokens atomically with owner-only (`0600`) permissions on Unix.
pub fn save_token(storage_root: &Path, token: &StoredToken) -> Result<(), String> {
    let path = token_path(storage_root);
    let json = serde_json::to_string_pretty(token).map_err(|e| e.to_string())?;
    storage_fs::atomic_write_string(&path, &json).map_err(|e| e.to_string())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(&path, perms).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn delete_token(storage_root: &Path) -> Result<(), String> {
    let path = token_path(storage_root);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

impl PkcePair {
    pub fn generate() -> Self {
        let mut raw = [0u8; 32];
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        raw[..16].copy_from_slice(a.as_bytes());
        raw[16..].copy_from_slice(b.as_bytes());
        let verifier = URL_SAFE_NO_PAD.encode(raw);
        Self::from_verifier(verifier)
    }

    pub fn from_verifier(verifier: String) -> Self {
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(digest);
        Self {
            verifier,
            challenge,
        }
    }
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn build_auth_url(
    client_id: &str,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
) -> String {
    format!(
        "{AUTH_ENDPOINT}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&code_challenge={}&code_challenge_method=S256&state={}",
        percent_encode(client_id),
        percent_encode(redirect_uri),
        percent_encode(GDRIVE_SCOPE_FILE),
        percent_encode(code_challenge),
        percent_encode(state),
    )
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_query_params(request_target: &str) -> Vec<(String, String)> {
    let Some((_, query)) = request_target.split_once('?') else {
        return Vec::new();
    };
    query
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn exchange_token(params: &[(&str, &str)]) -> Result<StoredToken, String> {
    let resp = ureq::post(TOKEN_ENDPOINT)
        .send_form(params)
        .map_err(|e| format!("OAuth token request failed: {e}"))?;
    let body: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("invalid OAuth token response: {e}"))?;

    let access_token = body["access_token"]
        .as_str()
        .ok_or_else(|| "missing access_token in OAuth response".to_owned())?
        .to_owned();
    let expires_in = body["expires_in"].as_u64().unwrap_or(3600);
    let refresh_token = body["refresh_token"].as_str().map(str::to_owned);

    Ok(StoredToken {
        access_token,
        refresh_token,
        expires_at_epoch_secs: now_epoch_secs().saturating_add(expires_in),
    })
}

pub fn refresh_access_token(
    storage_root: &Path,
    creds: &GDriveCredentials,
    token: &StoredToken,
) -> Result<StoredToken, String> {
    let refresh_tok = token
        .refresh_token
        .as_deref()
        .ok_or_else(|| "no refresh_token stored — run `copinote login` again".to_owned())?;

    let mut form = vec![
        ("client_id", creds.client_id.as_str()),
        ("refresh_token", refresh_tok),
        ("grant_type", "refresh_token"),
    ];
    if let Some(secret) = creds.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }

    let mut fresh = exchange_token(&form)?;
    if fresh.refresh_token.is_none() {
        fresh.refresh_token = Some(refresh_tok.to_owned());
    }
    save_token(storage_root, &fresh)?;
    Ok(fresh)
}

/// Deletes the stored OAuth token and sync state (auto log-out), then saves the replacement
/// Google Drive OAuth credentials atomically into `<storage_root>/config.toml` (`0600`).
pub fn replace_credentials_and_logout(
    storage_root: &Path,
    creds: &GDriveCredentials,
) -> Result<(), String> {
    delete_token(storage_root)?;
    crate::remote::sync::SyncStateFile::delete(storage_root)?;
    save_credentials(storage_root, creds)?;
    Ok(())
}

/// Runs the interactive OAuth 2.0 PKCE loopback login flow using the system browser (`xdg-open`).
pub fn login_interactive(storage_root: &Path) -> Result<StoredToken, String> {
    let creds = match GDriveCredentials::load(storage_root) {
        Some(existing) => existing,
        None => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut reader = stdin.lock();
            let mut writer = stdout.lock();
            let entered = prompt_credentials_from(&mut reader, &mut writer)?;
            save_credentials(storage_root, &entered)?;
            println!(
                "Saved Google Drive credentials to {}/{CONFIG_FILE_NAME}.\n",
                storage_root.display()
            );
            entered
        }
    };

    login_with_credentials(storage_root, &creds)
}

/// Prompts for new Google Drive OAuth credentials, automatically logs out (clearing stored
/// token and sync state), saves the new credentials to `config.toml`, and signs back in via
/// the browser. Leaves existing credentials and session intact if the prompt fails or is empty.
pub fn reauth_interactive(storage_root: &Path) -> Result<StoredToken, String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let entered = prompt_credentials_from(&mut reader, &mut writer)?;

    if std::env::var("COPINOTE_GDRIVE_CLIENT_ID")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        eprintln!(
            "Warning: COPINOTE_GDRIVE_CLIENT_ID is set in the environment and will override {}/{CONFIG_FILE_NAME} on future runs.",
            storage_root.display()
        );
    }

    replace_credentials_and_logout(storage_root, &entered)?;
    println!(
        "Signed out from previous session and updated Google Drive credentials in {}/{CONFIG_FILE_NAME}.\n",
        storage_root.display()
    );

    login_with_credentials(storage_root, &entered)
}

fn login_with_credentials(
    storage_root: &Path,
    creds: &GDriveCredentials,
) -> Result<StoredToken, String> {

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("failed to bind OAuth loopback listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let pkce = PkcePair::generate();
    let state = uuid::Uuid::new_v4().simple().to_string();
    let auth_url = build_auth_url(&creds.client_id, &redirect_uri, &pkce.challenge, &state);

    println!("Opening browser for Google Drive sign-in...\nIf it does not open automatically, visit:\n{auth_url}\n");
    let _ = Command::new("xdg-open")
        .arg(&auth_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    let (mut stream, _) = listener
        .accept()
        .map_err(|e| format!("OAuth callback failed: {e}"))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(|e| format!("failed to read OAuth callback: {e}"))?;

    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let params = parse_query_params(target);
    let returned_state = params
        .iter()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let code = params
        .iter()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.as_str());

    let (status_line, body, result) = if returned_state != state {
        (
            "400 Bad Request",
            "OAuth state mismatch. You may close this window.",
            Err("OAuth state mismatch".to_owned()),
        )
    } else if let Some(auth_code) = code {
        (
            "200 OK",
            "Copinote signed in to Google Drive! You may close this window.",
            Ok(auth_code.to_owned()),
        )
    } else {
        (
            "400 Bad Request",
            "Authorization cancelled or missing code. You may close this window.",
            Err("authorization code missing in callback".to_owned()),
        )
    };

    let response = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();

    let auth_code = result?;
    let mut form = vec![
        ("client_id", creds.client_id.as_str()),
        ("code", auth_code.as_str()),
        ("code_verifier", pkce.verifier.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("grant_type", "authorization_code"),
    ];
    if let Some(secret) = creds.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }

    let token = exchange_token(&form)?;
    save_token(storage_root, &token)?;
    Ok(token)
}
