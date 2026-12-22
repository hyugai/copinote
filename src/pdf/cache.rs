use std::fs;
use std::path::{Path, PathBuf};

use crate::error::PdfError;
use crate::pdf::{OutlineEntry, PageBBoxes, PdfBackend, PdfResult};

pub const DEFAULT_RENDER_DPI: u16 = 200;

pub fn page_png_path(cache_dir: &Path, page: usize, dpi: u16) -> PathBuf {
    cache_dir.join(format!("page-{page}-{dpi}.png"))
}

pub fn bboxes_json_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("bboxes.json")
}

pub fn outline_json_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("outline.json")
}

/// Loads cached outline entries from `.cache/outline.json` without invoking any PDF tool.
pub fn load_cached_outline(cache_dir: &Path) -> Vec<OutlineEntry> {
    let path = outline_json_path(cache_dir);
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<OutlineEntry>>(&content).unwrap_or_default()
}

/// Loads cached outline from `.cache/outline.json`, extracting via `backend` if missing.
pub fn get_or_extract_outline(
    backend: &dyn PdfBackend,
    pdf_path: &Path,
    cache_dir: &Path,
) -> PdfResult<Vec<OutlineEntry>> {
    let path = outline_json_path(cache_dir);
    if path.exists() {
        let content = fs::read_to_string(&path).map_err(|source| PdfError::Io {
            path: path.clone(),
            source,
        })?;
        if let Ok(parsed) = serde_json::from_str::<Vec<OutlineEntry>>(&content) {
            return Ok(parsed);
        }
    }

    let outline = backend.extract_outline(pdf_path)?;
    fs::create_dir_all(cache_dir).map_err(|source| PdfError::Io {
        path: cache_dir.to_path_buf(),
        source,
    })?;
    let encoded = serde_json::to_string(&outline)?;
    fs::write(&path, encoded).map_err(|source| PdfError::Io { path, source })?;
    Ok(outline)
}

pub fn bboxes_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("bboxes")
}

pub fn page_bboxes_json_path(cache_dir: &Path, page: usize) -> PathBuf {
    bboxes_dir(cache_dir).join(format!("page-{page}.json"))
}

fn write_per_page_bboxes(cache_dir: &Path, pages: &[PageBBoxes]) -> PdfResult<()> {
    let dir = bboxes_dir(cache_dir);
    fs::create_dir_all(&dir).map_err(|source| PdfError::Io {
        path: dir.clone(),
        source,
    })?;
    for page in pages {
        let path = page_bboxes_json_path(cache_dir, page.page);
        let encoded = serde_json::to_string(page)?;
        fs::write(&path, encoded).map_err(|source| PdfError::Io { path, source })?;
    }
    Ok(())
}

fn read_page_bboxes_file(path: &Path) -> PdfResult<Option<PageBBoxes>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(path).map_err(|source| PdfError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(serde_json::from_str::<PageBBoxes>(&content).ok())
}

/// Loads bounding boxes for a single `page` lazily from `.cache/bboxes/page-{page}.json`.
///
/// - Fast path: reads and parses only that single page file (~32 KB avg).
/// - Migration path: if legacy `.cache/bboxes.json` exists, splits it once into per-page files.
/// - Extract path: runs `backend.extract_bboxes`, writes per-page files, and returns only `page`.
pub fn get_or_extract_page_bboxes(
    backend: &dyn PdfBackend,
    pdf_path: &Path,
    cache_dir: &Path,
    page: usize,
) -> PdfResult<Option<PageBBoxes>> {
    if page == 0 {
        return Ok(None);
    }

    let page_path = page_bboxes_json_path(cache_dir, page);
    if let Some(parsed) = read_page_bboxes_file(&page_path)? {
        return Ok(Some(parsed));
    }

    let legacy_path = bboxes_json_path(cache_dir);
    if legacy_path.exists() {
        let content = fs::read_to_string(&legacy_path).map_err(|source| PdfError::Io {
            path: legacy_path.clone(),
            source,
        })?;
        if let Ok(pages) = serde_json::from_str::<Vec<PageBBoxes>>(&content) {
            write_per_page_bboxes(cache_dir, &pages)?;
            return Ok(pages.into_iter().find(|p| p.page == page));
        }
    }

    let pages = backend.extract_bboxes(pdf_path)?;
    if !pages.is_empty() {
        write_per_page_bboxes(cache_dir, &pages)?;
    }
    Ok(pages.into_iter().find(|p| p.page == page))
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

/// Removes cached rendered `page-*.png` images inside `.cache/`, preserving
/// `.cache/outline.json` and `.cache/bboxes/`.
pub fn clear_rendered_page_pngs(cache_dir: &Path) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with("page-")
            && name.ends_with(".png")
        {
            let _ = fs::remove_file(&path);
        }
    }
}
