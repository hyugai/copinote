use std::fs;
use std::path::{Path, PathBuf};

use crate::error::PdfError;
use crate::pdf::{PageBBoxes, PdfBackend, PdfResult};

pub const DEFAULT_RENDER_DPI: u16 = 150;

pub fn page_png_path(cache_dir: &Path, page: usize, dpi: u16) -> PathBuf {
    cache_dir.join(format!("page-{page}-{dpi}.png"))
}

pub fn bboxes_json_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("bboxes.json")
}

/// Returns the cached PNG path for `(page, dpi)`, rendering via `backend` if missing.
pub fn get_or_render_page(
    backend: &dyn PdfBackend,
    pdf_path: &Path,
    cache_dir: &Path,
    page: usize,
    dpi: u16,
) -> PdfResult<PathBuf> {
    let png_path = page_png_path(cache_dir, page, dpi);
    if png_path.exists() {
        return Ok(png_path);
    }
    fs::create_dir_all(cache_dir).map_err(|source| PdfError::Io {
        path: cache_dir.to_path_buf(),
        source,
    })?;
    backend.render_page(pdf_path, page, dpi, &png_path)
}

/// Loads cached bounding boxes from `.cache/bboxes.json`, extracting via `backend` if missing.
pub fn get_or_extract_bboxes(
    backend: &dyn PdfBackend,
    pdf_path: &Path,
    cache_dir: &Path,
) -> PdfResult<Vec<PageBBoxes>> {
    let json_path = bboxes_json_path(cache_dir);
    if json_path.exists() {
        let content = fs::read_to_string(&json_path).map_err(|source| PdfError::Io {
            path: json_path.clone(),
            source,
        })?;
        if let Ok(parsed) = serde_json::from_str::<Vec<PageBBoxes>>(&content) {
            return Ok(parsed);
        }
    }

    let pages = backend.extract_bboxes(pdf_path)?;
    fs::create_dir_all(cache_dir).map_err(|source| PdfError::Io {
        path: cache_dir.to_path_buf(),
        source,
    })?;
    let encoded = serde_json::to_string(&pages)?;
    fs::write(&json_path, encoded).map_err(|source| PdfError::Io {
        path: json_path,
        source,
    })?;
    Ok(pages)
}
