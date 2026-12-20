use crate::config::CHAPTERS_DIR_NAME;
use crate::domain::slugify;
use crate::error::DomainError;

pub const UNDERLINE_LINK_PREFIX: &str = "copinote://ul/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    /// Relative path inside the DOM directory (e.g., `chapters/01-intro.md`).
    pub rel_path: String,
    pub title: String,
    pub content: String,
}

impl Chapter {
    pub fn new(index: usize, title: impl Into<String>) -> Result<Self, DomainError> {
        let title = title.into();
        let trimmed = title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let rel_path = format!("{CHAPTERS_DIR_NAME}/{index:02}-{slug}.md");
        let content = format!(
            "# {trimmed}\n\n## Section\n\n### Subsection\n\nParagraph annotation.\n"
        );

        Ok(Self {
            rel_path,
            title: trimmed,
            content,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnderlineLink {
    pub label: String,
    pub underline_id: String,
}

/// Formats a Markdown blockquote linking back to an underline in `annotations.json`.
pub fn format_underline_quote(page: usize, underline_id: &str, quote: &str) -> String {
    let quoted_lines = quote
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{quoted_lines}\n> — [p.{page}]({UNDERLINE_LINK_PREFIX}{underline_id})\n"
    )
}

/// Extracts all `[label](copinote://ul/<id>)` references from Markdown content.
pub fn extract_underline_links(markdown: &str) -> Vec<UnderlineLink> {
    let mut links = Vec::new();
    let needle = format!("]({UNDERLINE_LINK_PREFIX}");
    let mut search_from = 0;

    while let Some(rel_mid) = markdown[search_from..].find(&needle) {
        let mid = search_from + rel_mid;
        let url_start = mid + needle.len();
        let Some(rel_end) = markdown[url_start..].find(')') else {
            break;
        };
        let url_end = url_start + rel_end;
        let underline_id = markdown[url_start..url_end].trim();

        let label = markdown[..mid]
            .rfind('[')
            .map(|start| markdown[start + 1..mid].to_owned())
            .unwrap_or_default();

        if !underline_id.is_empty() {
            links.push(UnderlineLink {
                label,
                underline_id: underline_id.to_owned(),
            });
        }

        search_from = url_end + 1;
    }

    links
}

/// Removes Markdown lines referencing the given underline ID, returning the updated text
/// and the count of removed lines.
pub fn remove_underline_references(markdown: &str, underline_id: &str) -> (String, usize) {
    let target = format!("{UNDERLINE_LINK_PREFIX}{underline_id})");
    let mut removed = 0;
    let kept: Vec<&str> = markdown
        .lines()
        .filter(|line| {
            if line.contains(&target) {
                removed += 1;
                false
            } else {
                true
            }
        })
        .collect();

    let mut result = kept.join("\n");
    if markdown.ends_with('\n') && !result.is_empty() {
        result.push('\n');
    }
    (result, removed)
}
