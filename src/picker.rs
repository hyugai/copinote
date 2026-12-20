use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickOutcome {
    /// User picked a PDF file path to import/open.
    Selected(PathBuf),
    /// User dismissed or cancelled the dialog.
    Cancelled,
    /// No modal picker dialog was found; opened a detached external file manager instead.
    OpenedExternalBrowser { tool: &'static str, dir: PathBuf },
    /// No supported picker or file manager was found in PATH.
    Unavailable,
}

/// Pluggable external file picker trait (mockable in tests).
pub trait FilePicker: Send + Sync {
    fn pick_pdf(&self, start_dir: &Path) -> Result<PickOutcome, String>;
}

/// System picker probing `kdialog` (KDE/Dolphin native dialog) -> `zenity` ->
/// detached `dolphin` / `xdg-open` fallback.
#[derive(Debug, Default, Clone)]
pub struct SystemFilePicker;

impl SystemFilePicker {
    pub fn new() -> Self {
        Self
    }

    fn tool_available(tool: &str) -> bool {
        Command::new(tool)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    fn run_kdialog(start_dir: &Path) -> Result<PickOutcome, String> {
        let output = Command::new("kdialog")
            .arg("--getopenfilename")
            .arg(start_dir)
            .arg("*.pdf|PDF files (*.pdf)")
            .output()
            .map_err(|e| format!("failed to launch kdialog: {e}"))?;

        if !output.status.success() {
            return Ok(PickOutcome::Cancelled);
        }
        let chosen = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if chosen.is_empty() {
            Ok(PickOutcome::Cancelled)
        } else {
            Ok(PickOutcome::Selected(PathBuf::from(chosen)))
        }
    }

    fn run_zenity(start_dir: &Path) -> Result<PickOutcome, String> {
        let start_arg = format!("--filename={}/", start_dir.display());
        let output = Command::new("zenity")
            .args([
                "--file-selection",
                "--file-filter=PDF files | *.pdf",
                &start_arg,
            ])
            .output()
            .map_err(|e| format!("failed to launch zenity: {e}"))?;

        if !output.status.success() {
            return Ok(PickOutcome::Cancelled);
        }
        let chosen = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if chosen.is_empty() {
            Ok(PickOutcome::Cancelled)
        } else {
            Ok(PickOutcome::Selected(PathBuf::from(chosen)))
        }
    }

    fn spawn_browser(tool: &'static str, start_dir: &Path) -> Result<PickOutcome, String> {
        Command::new(tool)
            .arg(start_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to launch {tool}: {e}"))?;
        Ok(PickOutcome::OpenedExternalBrowser {
            tool,
            dir: start_dir.to_path_buf(),
        })
    }
}

impl FilePicker for SystemFilePicker {
    fn pick_pdf(&self, start_dir: &Path) -> Result<PickOutcome, String> {
        if Self::tool_available("kdialog") {
            return Self::run_kdialog(start_dir);
        }
        if Self::tool_available("zenity") {
            return Self::run_zenity(start_dir);
        }
        if Self::tool_available("dolphin") {
            return Self::spawn_browser("dolphin", start_dir);
        }
        if Self::tool_available("xdg-open") {
            return Self::spawn_browser("xdg-open", start_dir);
        }
        Ok(PickOutcome::Unavailable)
    }
}
