pub mod annotations;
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

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedPdfAnnotation {
    pub page: usize,
    pub subtype: String,
    pub rects: Vec<NormalizedRect>,
    pub quote: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnnotationScanReport {
    pub annotations: Vec<ExtractedPdfAnnotation>,
    /// Counts of non-text-markup annotations (excluding `/Link` and `/Popup`) seen during scan.
    pub unhandled_subtypes: std::collections::BTreeMap<String, usize>,
    /// Non-fatal parse/decryption warning when `lopdf` could not fully inspect the PDF.
    pub warning: Option<String>,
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
    /// Extracts plain text for each 1-indexed page (`out[page - 1]`).
    fn extract_page_texts(&self, _pdf_path: &Path) -> PdfResult<Vec<String>> {
        Ok(Vec::new())
    }
    /// Extracts embedded annotations from the PDF file.
    fn extract_annotations(&self, _pdf_path: &Path) -> PdfResult<Vec<ExtractedPdfAnnotation>> {
        Ok(Vec::new())
    }
    /// Extracts embedded annotations along with diagnostic counts and any non-fatal warnings.
    fn extract_annotations_report(&self, pdf_path: &Path) -> PdfResult<AnnotationScanReport> {
        Ok(AnnotationScanReport {
            annotations: self.extract_annotations(pdf_path)?,
            ..AnnotationScanReport::default()
        })
    }
}

/// Hints glibc to release freed heap pages back to the OS (no-op on non-glibc targets).
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        let _ = malloc_trim(0);
    }
}
