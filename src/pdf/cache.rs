use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::PdfError;
use crate::pdf::{OutlineEntry, PageBBoxes, PdfBackend, PdfResult};

pub const DEFAULT_RENDER_DPI: u16 = 200;
/// Maximum total size of rendered `page-*.png` files kept per DOM `.cache/`.
pub const DEFAULT_MAX_DOM_PNG_CACHE_BYTES: u64 = 50 * 1024 * 1024;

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

/// Loads per-page `PageBBoxes` for the entire PDF (sorted by page number).
/// Reuses existing `.cache/bboxes/page-*.json` files when present, migrates legacy
/// `.cache/bboxes.json` once if found, or extracts via `backend` otherwise.
pub fn get_or_extract_all_page_bboxes(
    backend: &dyn PdfBackend,
    pdf_path: &Path,
    cache_dir: &Path,
) -> PdfResult<Vec<PageBBoxes>> {
    let dir = bboxes_dir(cache_dir);
    let mut pages = read_all_per_page_bboxes(&dir);
    if !pages.is_empty() {
        return Ok(pages);
    }

    let legacy_path = bboxes_json_path(cache_dir);
    if legacy_path.exists() {
        let content = fs::read_to_string(&legacy_path).map_err(|source| PdfError::Io {
            path: legacy_path.clone(),
            source,
        })?;
        if let Ok(mut parsed) = serde_json::from_str::<Vec<PageBBoxes>>(&content) {
            write_per_page_bboxes(cache_dir, &parsed)?;
            parsed.sort_by_key(|p| p.page);
            return Ok(parsed);
        }
    }

    pages = backend.extract_bboxes(pdf_path)?;
    if !pages.is_empty() {
        write_per_page_bboxes(cache_dir, &pages)?;
        pages.sort_by_key(|p| p.page);
    }
    Ok(pages)
}

fn read_all_per_page_bboxes(dir: &Path) -> Vec<PageBBoxes> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("page-") || !name.ends_with(".json") {
            continue;
        }
        if let Ok(Some(page)) = read_page_bboxes_file(&path) {
            out.push(page);
        }
    }
    out.sort_by_key(|p| p.page);
    out
}

/// Returns the cached PNG path for `(page, dpi)`, rendering via `backend` if missing.
/// Evicts the oldest rendered `page-*.png` files when the DOM cache exceeds
/// `DEFAULT_MAX_DOM_PNG_CACHE_BYTES`.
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
    let rendered = backend.render_page(pdf_path, page, dpi, &png_path)?;
    let _ = evict_png_cache_to_limit(cache_dir, DEFAULT_MAX_DOM_PNG_CACHE_BYTES, Some(&rendered));
    Ok(rendered)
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

fn is_rendered_page_png(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with("page-") && name.ends_with(".png"))
}

fn remove_page_pngs(cache_dir: &Path) -> (usize, u64) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return (0, 0);
    };
    let mut removed_files = 0usize;
    let mut reclaimed_bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if is_rendered_page_png(&path) {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(&path).is_ok() {
                removed_files += 1;
                reclaimed_bytes += len;
            }
        }
    }
    (removed_files, reclaimed_bytes)
}

/// Evicts oldest rendered `page-*.png` files inside `cache_dir` until total size is
/// `<= max_bytes`, skipping `protect` if provided. Preserves `outline.json` and `bboxes/`.
pub fn evict_png_cache_to_limit(cache_dir: &Path, max_bytes: u64, protect: Option<&Path>) -> u64 {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes = 0u64;

    for entry in entries.flatten() {
        let path = entry.path();
        if !is_rendered_page_png(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let len = meta.len();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total_bytes += len;
        files.push((path, len, modified));
    }

    if total_bytes <= max_bytes {
        return 0;
    }

    files.sort_by_key(|(_, _, modified)| *modified);
    let mut reclaimed = 0u64;
    for (path, len, _) in files {
        if total_bytes <= max_bytes {
            break;
        }
        if protect.is_some_and(|p| p == path.as_path()) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
            reclaimed += len;
        }
    }
    reclaimed
}

/// Removes cached rendered `page-*.png` images inside `.cache/`, preserving
/// `.cache/outline.json` and `.cache/bboxes/`.
pub fn clear_rendered_page_pngs(cache_dir: &Path) {
    let _ = remove_page_pngs(cache_dir);
}

/// Removes regeneratable `page-*.png` caches across all DOMs under `projects_dir`,
/// preserving PDFs, annotations, outlines, bboxes, and Markdown notes.
pub fn clear_all_rendered_page_pngs(projects_dir: &Path) -> (usize, u64) {
    let Ok(projects) = fs::read_dir(projects_dir) else {
        return (0, 0);
    };
    let mut total_files = 0usize;
    let mut total_bytes = 0u64;
    for project in projects.flatten() {
        let doms_dir = project.path().join(crate::config::DOMS_DIR_NAME);
        let Ok(doms) = fs::read_dir(doms_dir) else {
            continue;
        };
        for dom in doms.flatten() {
            let cache_dir = dom.path().join(crate::config::CACHE_DIR_NAME);
            if cache_dir.is_dir() {
                let (files, bytes) = remove_page_pngs(&cache_dir);
                total_files += files;
                total_bytes += bytes;
            }
        }
    }
    (total_files, total_bytes)
}
