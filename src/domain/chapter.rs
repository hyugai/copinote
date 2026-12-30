use crate::config::CHAPTERS_DIR_NAME;
use crate::domain::slugify;
use crate::error::DomainError;

pub const UNDERLINE_LINK_PREFIX: &str = "copinote://ul/";

/// Formats a chapter-note relative path in `chapters/<lowercase-dashed-name>.md` format.
pub fn format_chapter_rel_path(slug: &str) -> String {
    format!("{CHAPTERS_DIR_NAME}/{slug}.md")
}

/// Parses the numeric chapter index from legacy `c<n>.<slug>.md` or `<nn>-<slug>.md` names.
pub fn parse_chapter_index(file_name: &str) -> Option<usize> {
    let stem = file_name.strip_suffix(".md").unwrap_or(file_name);
    if let Some(rest) = stem.strip_prefix('c')
        && let Some((num, slug)) = rest.split_once('.')
        && !num.is_empty()
        && !slug.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return num.parse::<usize>().ok();
    }
    if let Some((num, slug)) = stem.split_once('-')
        && !num.is_empty()
        && !slug.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return num.parse::<usize>().ok();
    }
    None
}

/// If `rel_path` uses a legacy numbered prefix (`chapters/c<n>.<slug>.md` or
/// `chapters/<nn>-<slug>.md`), returns the renamed `chapters/<slug>.md` path.
pub fn parse_legacy_chapter_rename(rel_path: &str) -> Option<String> {
    let file = rel_path.rsplit('/').next()?;
    let stem = file.strip_suffix(".md")?;
    if let Some(rest) = stem.strip_prefix('c')
        && let Some((num_str, slug)) = rest.split_once('.')
        && !num_str.is_empty()
        && !slug.is_empty()
        && num_str.chars().all(|c| c.is_ascii_digit())
    {
        return Some(format_chapter_rel_path(slug));
    }
    if let Some((num_str, slug)) = stem.split_once('-')
        && num_str.len() >= 2
        && !slug.is_empty()
        && num_str.chars().all(|c| c.is_ascii_digit())
    {
        return Some(format_chapter_rel_path(slug));
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    /// Relative path inside the DOM directory (e.g., `chapters/intro.md`).
    pub rel_path: String,
    pub title: String,
    pub content: String,
}

/// A recursive outline section used to generate structured chapter Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSection {
    pub title: String,
    pub page: usize,
    pub children: Vec<ChapterSection>,
}

/// Groups raw extracted text lines into clean Markdown paragraphs separated by blank lines.
pub fn extract_paragraphs(lines: &[&str]) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut buf: Vec<&str> = Vec::new();

    let flush = |buf: &mut Vec<&str>, out: &mut Vec<String>| {
        if buf.is_empty() {
            return;
        }
        let joined = buf
            .drain(..)
            .flat_map(|l| l.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = joined.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_owned());
        }
    };

    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            flush(&mut buf, &mut paragraphs);
        } else {
            buf.push(t);
        }
    }
    flush(&mut buf, &mut paragraphs);
    paragraphs
}

/// Returns the relative directory holding child chapter notes for `chapter_rel_path`.
/// Example: `chapters/intro.md` -> `chapters/intro`.
pub fn chapter_child_dir_rel(chapter_rel_path: &str) -> &str {
    chapter_rel_path
        .strip_suffix(".md")
        .unwrap_or(chapter_rel_path)
}

/// Returns the parent chapter relative path for a nested chapter note, or `None` for top-level.
/// Example: `chapters/intro/background.md` -> `Some("chapters/intro.md")`.
pub fn parent_chapter_rel(rel_path: &str) -> Option<String> {
    let (dir, _) = rel_path.rsplit_once('/')?;
    if dir == CHAPTERS_DIR_NAME {
        None
    } else {
        Some(format!("{dir}.md"))
    }
}

impl Chapter {
    pub fn new(_index: usize, title: impl Into<String>) -> Result<Self, DomainError> {
        let title = title.into();
        let trimmed = title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let rel_path = format_chapter_rel_path(&slug);
        let content = format!("# {trimmed}\n");

        Ok(Self {
            rel_path,
            title: trimmed,
            content,
        })
    }

    /// Creates a chapter Markdown file with optional YAML `page:` frontmatter
    /// and title only (user-underlined quotes are appended as created).
    pub fn new_with_outline(
        _index: usize,
        title: impl Into<String>,
        page: Option<usize>,
        _subsections: &[String],
    ) -> Result<Self, DomainError> {
        let section = ChapterSection {
            title: title.into(),
            page: page.unwrap_or(1).max(1),
            children: Vec::new(),
        };
        Self::new_structured(0, &section, section.page, &[], None)
    }

    /// Creates an underline-only chapter/section Markdown file containing YAML `page:` frontmatter
    /// (logical link to the PDF page), `# <Title>`, and any existing underlines assigned to this
    /// section. Nested outline children are emitted as separate nested note files.
    pub fn new_structured(
        _index: usize,
        section: &ChapterSection,
        end_page: usize,
        _page_texts: &[String],
        annotations: Option<&crate::domain::AnnotationsFile>,
    ) -> Result<Self, DomainError> {
        let trimmed = section.title.trim().to_owned();
        let slug = slugify(&trimmed)?;
        let rel_path = format_chapter_rel_path(&slug);

        let ch_start = section.page.max(1);
        let ch_end = end_page.max(ch_start);

        let mut content = format!("---\npage: {ch_start}\n---\n\n# {trimmed}\n");

        if let Some(ann) = annotations {
            let matching: Vec<_> = ann
                .underlines
                .iter()
                .filter(|ul| ul.page >= ch_start && ul.page <= ch_end)
                .collect();
            for ul in matching {
                content.push('\n');
                content.push_str(&format_underline_quote(ul.page, &ul.id, &ul.quote));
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

/// Formats a Markdown blockquote for an underline (without appending a `[p.<n>]` link line).
pub fn format_underline_quote(_page: usize, _underline_id: &str, quote: &str) -> String {
    let quoted_lines = quote
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{quoted_lines}\n")
}

/// Normalizes a blockquote line or quote string for case- and whitespace-insensitive matching.
pub fn normalize_blockquote_text(s: &str) -> String {
    s.lines()
        .map(|line| line.trim_start().trim_start_matches('>').trim())
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn quote_line_targets(quote: &str) -> Vec<String> {
    quote
        .lines()
        .map(normalize_blockquote_text)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Returns how many times `quote` appears as matching blockquote line(s) in `markdown`.
pub fn count_underline_quote_refs(markdown: &str, quote: &str) -> usize {
    let targets = quote_line_targets(quote);
    if targets.is_empty() {
        return 0;
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + targets.len() <= lines.len() {
        let matched = targets.iter().enumerate().all(|(offset, target)| {
            let raw = lines[i + offset].trim_start();
            raw.starts_with('>') && normalize_blockquote_text(raw) == *target
        });
        if matched {
            count += 1;
            i += targets.len();
        } else {
            i += 1;
        }
    }
    count
}

/// Returns true if `markdown` already contains a blockquote matching `quote`.
pub fn contains_underline_quote(markdown: &str, quote: &str) -> bool {
    count_underline_quote_refs(markdown, quote) > 0
}

/// Removes blockquote line(s) matching `quote` from `markdown`, returning updated text and
/// the count of removed blockquote occurrences.
pub fn remove_underline_quote(markdown: &str, quote: &str) -> (String, usize) {
    let targets = quote_line_targets(quote);
    if targets.is_empty() {
        return (markdown.to_owned(), 0);
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut kept = Vec::with_capacity(lines.len());
    let mut removed = 0usize;
    let mut i = 0usize;
    while i < lines.len() {
        let matched = i + targets.len() <= lines.len()
            && targets.iter().enumerate().all(|(offset, target)| {
                let raw = lines[i + offset].trim_start();
                raw.starts_with('>') && normalize_blockquote_text(raw) == *target
            });
        if matched {
            removed += 1;
            i += targets.len();
        } else {
            kept.push(lines[i]);
            i += 1;
        }
    }
    let mut result = kept.join("\n");
    if markdown.ends_with('\n') && !result.is_empty() {
        result.push('\n');
    }
    (result, removed)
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

/// Removes legacy `> — [p.<n>](copinote://ul/<id>)` (or `> - [p.<n>]...`) citation lines
/// from Markdown content, returning `(cleaned, removed_count)`.
pub fn strip_legacy_underline_link_lines(markdown: &str) -> (String, usize) {
    let mut removed = 0usize;
    let kept: Vec<&str> = markdown
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            let is_legacy = trimmed.contains(UNDERLINE_LINK_PREFIX)
                && (trimmed.starts_with("> — [") || trimmed.starts_with("> - ["));
            if is_legacy {
                removed += 1;
                false
            } else {
                true
            }
        })
        .collect();
    if removed == 0 {
        return (markdown.to_owned(), 0);
    }
    let mut result = kept.join("\n");
    if markdown.ends_with('\n') && !result.is_empty() {
        result.push('\n');
    }
    (result, removed)
}
