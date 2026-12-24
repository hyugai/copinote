use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::domain::{SCHEMA_VERSION, new_prefixed_id, slugify};
use crate::error::DomainError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Project {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Result<Self, DomainError> {
        Self::new_with_parent(name, description, None)
    }

    pub fn new_with_parent(
        name: impl Into<String>,
        description: impl Into<String>,
        parent: Option<String>,
    ) -> Result<Self, DomainError> {
        let name = name.into();
        let trimmed = name.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let now = Utc::now();

        Ok(Self {
            version: SCHEMA_VERSION,
            id: new_prefixed_id("prj"),
            name: trimmed,
            slug,
            parent,
            description: description.into(),
            tags: Vec::new(),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn rename(&mut self, new_name: impl Into<String>) -> Result<String, DomainError> {
        let name = new_name.into();
        let trimmed = name.trim().to_owned();
        let new_slug = slugify(&trimmed)?;
        self.name = trimmed;
        self.slug = new_slug.clone();
        self.updated_at = Utc::now();
        Ok(new_slug)
    }

    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}
