pub mod cache;
pub mod overlay;
pub mod poppler;
pub mod sixel;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::NormalizedRect;
use crate::error::PdfError;

pub type PdfResult<T> = std::result::Result<T, PdfError>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordBox {
    pub text: String,
    pub rect: NormalizedRect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineBox {
    pub rect: NormalizedRect,
    pub words: Vec<WordBox>,
}

impl LineBox {
    pub fn joined_text(&self) -> String {
        self.words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageBBoxes {
    pub page: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    pub lines: Vec<LineBox>,
}

impl PageBBoxes {
    pub fn is_scanned(&self) -> bool {
        self.lines.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineEntry {
    pub title: String,
    pub page: usize,
    pub children: Vec<OutlineEntry>,
}

/// Pluggable PDF rendering & text-layout backend.
/// Currently implemented via Poppler CLI tools; can be swapped for `pdfium-render` later.
pub trait PdfBackend: Send + Sync {
    fn page_count(&self, pdf_path: &Path) -> PdfResult<usize>;
    fn render_page(&self, pdf_path: &Path, page: usize, dpi: u16, out_png: &Path)
        -> PdfResult<PathBuf>;
    fn extract_bboxes(&self, pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>>;
    fn extract_outline(&self, _pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
        Ok(Vec::new())
    }
}
