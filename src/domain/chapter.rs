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

    /// Creates a chapter Markdown file with optional YAML `page:` frontmatter
    /// and subsection `##` headings extracted from a PDF outline.
    pub fn new_with_outline(
        index: usize,
        title: impl Into<String>,
        page: Option<usize>,
        subsections: &[String],
    ) -> Result<Self, DomainError> {
        let title = title.into();
        let trimmed = title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let rel_path = format!("{CHAPTERS_DIR_NAME}/{index:02}-{slug}.md");

        let mut content = String::new();
        if let Some(p) = page.filter(|&p| p > 0) {
            content.push_str(&format!("---\npage: {p}\n---\n\n"));
        }
        content.push_str(&format!("# {trimmed}\n"));
        if subsections.is_empty() {
            content.push_str("\n## Section\n\n### Subsection\n\nParagraph annotation.\n");
        } else {
            for sub in subsections {
                let s = sub.trim();
                if !s.is_empty() {
                    content.push_str(&format!("\n## {s}\n"));
                }
            }
        }

        Ok(Self {
            rel_path,
            title: trimmed,
            content,
        })
    }
}

/// Parses an explicit `page: <N>` value from YAML frontmatter at the top of a chapter file.
pub fn parse_chapter_frontmatter_page(markdown: &str) -> Option<usize> {
    let rest = markdown.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    for line in rest[..end].lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("page:") {
            let page = val.trim().parse::<usize>().ok()?;
            if page > 0 {
                return Some(page);
            }
        }
    }
    None
}

/// Resolves a chapter's starting PDF page using:
/// 1. YAML frontmatter `page: <N>`
/// 2. First underline citation link (`copinote://ul/<id>` matched in `annotations` or `[p.<N>]`)
/// 3. Fallback `None` (caller defaults to page `1`).
pub fn resolve_chapter_page(
    markdown: &str,
    annotations: Option<&crate::domain::AnnotationsFile>,
) -> Option<usize> {
    if let Some(page) = parse_chapter_frontmatter_page(markdown) {
        return Some(page);
    }
    for link in extract_underline_links(markdown) {
        if let Some(ann) = annotations
            && let Some(ul) = ann.find(&link.underline_id)
            && ul.page > 0
        {
            return Some(ul.page);
        }
        if let Some(num) = link.label.trim().strip_prefix("p.")
            && let Ok(page) = num.trim().parse::<usize>()
            && page > 0
        {
            return Some(page);
        }
    }
    None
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
