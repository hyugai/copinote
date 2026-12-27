use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Notification payload when upstream has newer commits than local `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateNotice {
    pub behind_count: usize,
    pub latest_commit: String,
}

/// Checks upstream (`@{u}`) without blocking stdin or prompting for credentials.
/// Silently returns `None` when offline, detached, or missing a repo/remote.
pub fn check_for_updates() -> Option<UpdateNotice> {
    let env_override = std::env::var("COPINOTE_REPO_DIR").ok();
    let repo_dir = resolve_repo_dir(env_override.as_deref()).ok()?;

    let fetch = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "http.lowSpeedLimit=1000",
            "-c",
            "http.lowSpeedTime=5",
            "-C",
        ])
        .arg(&repo_dir)
        .args(["fetch", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if !fetch.success() {
        return None;
    }

    let count_out = Command::new("git")
        .arg("-C")
        .arg(&repo_dir)
        .args(["rev-list", "--count", "HEAD..@{u}"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !count_out.status.success() {
        return None;
    }
    let behind_count: usize = String::from_utf8_lossy(&count_out.stdout)
        .trim()
        .parse()
        .ok()?;
    if behind_count == 0 {
        return None;
    }

    let latest_commit = Command::new("git")
        .arg("-C")
        .arg(&repo_dir)
        .args(["log", "-1", "--format=%h %s", "@{u}"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();

    Some(UpdateNotice {
        behind_count,
        latest_commit,
    })
}

/// Spawns a detached background thread that checks for upstream updates and delivers a notice
/// if newer commits exist.
pub fn spawn_update_check() -> mpsc::Receiver<UpdateNotice> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Some(notice) = check_for_updates() {
            let _ = tx.send(notice);
        }
    });
    rx
}

/// Resolves the Copinote source repository root:
/// 1. `COPINOTE_REPO_DIR` env override when non-empty.
/// 2. Compile-time `CARGO_MANIFEST_DIR`.
///
/// Validates that both `Cargo.toml` and `.git` exist inside the resolved directory.
pub fn resolve_repo_dir(env_override: Option<&str>) -> Result<PathBuf, String> {
    let raw = env_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(env!("CARGO_MANIFEST_DIR"));
    let dir = PathBuf::from(raw);
    if !dir.join("Cargo.toml").is_file() {
        return Err(format!(
            "Copinote source repository not found at {}: missing Cargo.toml (set COPINOTE_REPO_DIR).",
            dir.display()
        ));
    }
    if !dir.join(".git").exists() {
        return Err(format!(
            "Directory {} is not a git repository: missing .git (set COPINOTE_REPO_DIR).",
            dir.display()
        ));
    }
    Ok(dir)
}

/// Chooses the target executable path for atomic installation.
///
/// Avoids overwriting a binary inside `target/` (which `cargo clean` removes), falling
/// back to `$HOME/.local/bin/copinote`.
pub fn resolve_install_path(
    current_exe: Option<&Path>,
    home: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(exe) = current_exe {
        let in_target = exe
            .components()
            .any(|c| c.as_os_str() == "target");
        if !in_target {
            return Ok(exe.to_path_buf());
        }
    }
    let home_dir = home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Could not determine install path (HOME is unset).".to_owned())?;
    Ok(PathBuf::from(home_dir)
        .join(".local")
        .join("bin")
        .join("copinote"))
}

/// Atomically installs `src` to `dest` via a sibling temp file + `rename`,
/// preventing `Text file busy` when updating the running executable.
pub fn install_binary_atomic(src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Install destination has no parent directory: {}", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create install directory {}: {e}",
            parent.display()
        )
    })?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".copinote-update-{}-{seq}.tmp",
        std::process::id()
    ));

    if let Err(e) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "Failed to copy {} to {}: {e}",
            src.display(),
            tmp.display()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Failed to set executable permissions on {}: {e}",
                tmp.display()
            ));
        }
    }

    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "Failed to replace {}: {e}",
            dest.display()
        ));
    }
    Ok(())
}

/// Checks `git status --porcelain` in `repo_dir` and errors if any uncommitted changes exist.
pub fn check_clean_working_tree(repo_dir: &Path) -> Result<(), String> {
    let output = Command::new("git")
        .args(["-C"])
        .arg(repo_dir)
        .args(["status", "--porcelain"])
        .output()
        .map_err(|e| format!("Failed to run git status: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "git status failed in {}: {}",
            repo_dir.display(),
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !stdout.trim().is_empty() {
        return Err(format!(
            "Working tree has uncommitted changes in {}. Commit or stash them before running `copinote update`.",
            repo_dir.display()
        ));
    }
    Ok(())
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<(), String> {
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("Failed to start {label}: {e}"))?;
    if !status.success() {
        return Err(format!("{label} failed (exit code: {status})."));
    }
    Ok(())
}

/// Runs the bare `copinote update` workflow:
/// 1. Verify clean git working tree (stops with a message if dirty).
/// 2. `git pull --ff-only`
/// 3. `cargo build --release`
/// 4. Atomic install to current executable (or `~/.local/bin/copinote` if run from `target/`).
/// 5. `cargo clean` to keep repository disk usage small.
pub fn run_update() -> Result<(), String> {
    let env_override = std::env::var("COPINOTE_REPO_DIR").ok();
    let repo_dir = resolve_repo_dir(env_override.as_deref())?;
    let current_exe = std::env::current_exe().ok();
    let home = std::env::var("HOME").ok();
    let install_path = resolve_install_path(current_exe.as_deref(), home.as_deref())?;
    let manifest_path = repo_dir.join("Cargo.toml");

    println!("Updating Copinote from {}...", repo_dir.display());
    check_clean_working_tree(&repo_dir)?;

    run_checked(
        Command::new("git")
            .arg("-C")
            .arg(&repo_dir)
            .args(["pull", "--ff-only"]),
        "git pull --ff-only",
    )?;

    run_checked(
        Command::new("cargo")
            .args(["build", "--release", "--manifest-path"])
            .arg(&manifest_path),
        "cargo build --release",
    )?;

    let built_bin = repo_dir.join("target").join("release").join("copinote");
    if !built_bin.is_file() {
        return Err(format!(
            "Expected release binary not found at {}",
            built_bin.display()
        ));
    }
    install_binary_atomic(&built_bin, &install_path)?;

    run_checked(
        Command::new("cargo")
            .args(["clean", "--manifest-path"])
            .arg(&manifest_path),
        "cargo clean",
    )?;

    println!("Updated Copinote at {}.", install_path.display());
    Ok(())
}
