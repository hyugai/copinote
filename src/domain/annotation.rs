use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::domain::{SCHEMA_VERSION, new_prefixed_id};
use crate::error::DomainError;

/// Rectangle normalized into `[0.0, 1.0]` relative to page width and height (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl NormalizedRect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Result<Self, DomainError> {
        for value in [x0, y0, x1, y1] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(DomainError::InvalidCoordinate { value });
            }
        }
        if x1 < x0 || y1 < y0 {
            return Err(DomainError::InvalidRect { x0, y0, x1, y1 });
        }
        Ok(Self { x0, y0, x1, y1 })
    }

    /// Normalizes PDF-space coordinates `(x_min, y_min, x_max, y_max)` against page dimensions.
    pub fn from_page_coords(
        x_min: f64,
        y_min: f64,
        x_max: f64,
        y_max: f64,
        page_width: f64,
        page_height: f64,
    ) -> Result<Self, DomainError> {
        if !page_width.is_finite()
            || !page_height.is_finite()
            || page_width <= 0.0
            || page_height <= 0.0
        {
            return Err(DomainError::InvalidRect {
                x0: x_min,
                y0: y_min,
                x1: x_max,
                y1: y_max,
            });
        }
        let clamp = |v: f64| v.clamp(0.0, 1.0);
        Self::new(
            clamp(x_min / page_width),
            clamp(y_min / page_height),
            clamp(x_max / page_width),
            clamp(y_max / page_height),
        )
    }

    /// Projects normalized coordinates into integer pixel coordinates for an image of size `(width, height)`.
    pub fn to_pixels(self, img_width: u32, img_height: u32) -> (u32, u32, u32, u32) {
        let w = img_width as f64;
        let h = img_height as f64;
        (
            (self.x0 * w).round() as u32,
            (self.y0 * h).round() as u32,
            (self.x1 * w).round() as u32,
            (self.y1 * h).round() as u32,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Underline {
    pub id: String,
    pub page: usize,
    pub rects: Vec<NormalizedRect>,
    pub quote: String,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl Underline {
    pub fn new(
        page: usize,
        rects: Vec<NormalizedRect>,
        quote: impl Into<String>,
        color: impl Into<String>,
        chapter: Option<String>,
    ) -> Result<Self, DomainError> {
        if page == 0 {
            return Err(DomainError::InvalidPage(page));
        }
        Ok(Self {
            id: new_prefixed_id("ul"),
            page,
            rects,
            quote: quote.into(),
            color: color.into(),
            chapter,
            created_at: Utc::now(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotationsFile {
    pub version: u32,
    pub pdf_sha256: String,
    #[serde(default)]
    pub underlines: Vec<Underline>,
}

impl AnnotationsFile {
    pub fn new(pdf_sha256: impl Into<String>) -> Self {
        Self {
            version: SCHEMA_VERSION,
            pdf_sha256: pdf_sha256.into(),
            underlines: Vec::new(),
        }
    }

    pub fn for_page(&self, page: usize) -> Vec<&Underline> {
        self.underlines.iter().filter(|u| u.page == page).collect()
    }

    pub fn find(&self, underline_id: &str) -> Option<&Underline> {
        self.underlines.iter().find(|u| u.id == underline_id)
    }

    pub fn add(&mut self, underline: Underline) {
        self.underlines.push(underline);
    }

    pub fn remove(&mut self, underline_id: &str) -> Option<Underline> {
        let pos = self.underlines.iter().position(|u| u.id == underline_id)?;
        Some(self.underlines.remove(pos))
    }
}
