pub mod annotation;
pub mod chapter;
pub mod dom;
pub mod note;
pub mod project;

pub use annotation::{AnnotationsFile, NormalizedRect, Underline};
pub use chapter::{
    Chapter, ChapterSection, UnderlineLink, contains_underline_quote, count_underline_quote_refs,
    extract_paragraphs, extract_underline_links, format_chapter_rel_path, format_underline_quote,
    normalize_blockquote_text, parse_chapter_frontmatter_page, parse_chapter_index,
    parse_legacy_chapter_rename, remove_underline_quote, resolve_chapter_page,
    strip_legacy_underline_link_lines,
};
pub use dom::{ChapterSavePoint, Dom};
pub use note::{Note, derive_note_title, note_child_dir_rel};
pub use project::Project;

use crate::error::DomainError;

pub const SCHEMA_VERSION: u32 = 1;

/// Converts a human-readable title into a filesystem-safe lowercase kebab-case slug.
pub fn slugify(input: &str) -> Result<String, DomainError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DomainError::EmptyName);
    }

    let mut slug = String::with_capacity(trimmed.len());
    let mut prev_dash = false;

    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.is_empty() {
        return Err(DomainError::InvalidSlug(input.to_owned()));
    }

    Ok(slug)
}

/// Generates a prefixed stable identifier (e.g., `prj_<uuid>`, `dom_<uuid>`, `ul_<uuid>`).
pub fn new_prefixed_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}
