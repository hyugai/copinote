use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::DEFAULT_PDF_FILE;
use crate::domain::{SCHEMA_VERSION, new_prefixed_id, slugify};
use crate::error::DomainError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dom {
    pub version: u32,
    pub id: String,
    pub title: String,
    pub slug: String,
    pub pdf_file: String,
    pub source_path: String,
    pub pdf_sha256: String,
    pub page_count: usize,
    #[serde(default)]
    pub chapters: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Dom {
    pub fn new(
        title: impl Into<String>,
        source_path: impl Into<String>,
        pdf_sha256: impl Into<String>,
        page_count: usize,
    ) -> Result<Self, DomainError> {
        let title = title.into();
        let trimmed = title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let now = Utc::now();

        Ok(Self {
            version: SCHEMA_VERSION,
            id: new_prefixed_id("dom"),
            title: trimmed,
            slug,
            pdf_file: DEFAULT_PDF_FILE.to_owned(),
            source_path: source_path.into(),
            pdf_sha256: pdf_sha256.into(),
            page_count,
            chapters: Vec::new(),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn rename(&mut self, new_title: impl Into<String>) -> Result<String, DomainError> {
        let title = new_title.into();
        let trimmed = title.trim().to_owned();
        let new_slug = slugify(&trimmed)?;
        self.title = trimmed;
        self.slug = new_slug.clone();
        self.updated_at = Utc::now();
        Ok(new_slug)
    }

    pub fn add_chapter_ref(&mut self, rel_path: impl Into<String>) {
        let rel_path = rel_path.into();
        if !self.chapters.contains(&rel_path) {
            self.chapters.push(rel_path);
            self.touch();
        }
    }

    pub fn remove_chapter_ref(&mut self, rel_path: &str) -> bool {
        let before = self.chapters.len();
        self.chapters.retain(|c| c != rel_path);
        let removed = self.chapters.len() != before;
        if removed {
            self.touch();
        }
        removed
    }

    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}
