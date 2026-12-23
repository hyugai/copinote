use std::path::{Path, PathBuf};
use std::process::Command;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::domain::NormalizedRect;
use crate::error::PdfError;
use crate::pdf::{LineBox, OutlineEntry, PageBBoxes, PdfBackend, PdfResult, WordBox};

pub const TOOL_PDFINFO: &str = "pdfinfo";
pub const TOOL_PDFTOPPM: &str = "pdftoppm";
pub const TOOL_PDFTOTEXT: &str = "pdftotext";
pub const TOOL_PDFTOHTML: &str = "pdftohtml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopplerStatus {
    pub pdfinfo: bool,
    pub pdftoppm: bool,
    pub pdftotext: bool,
}

impl PopplerStatus {
    pub fn all_present(&self) -> bool {
        self.pdfinfo && self.pdftoppm && self.pdftotext
    }

    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.pdfinfo {
            out.push(TOOL_PDFINFO);
        }
        if !self.pdftoppm {
            out.push(TOOL_PDFTOPPM);
        }
        if !self.pdftotext {
            out.push(TOOL_PDFTOTEXT);
        }
        out
    }
}

#[derive(Debug, Default, Clone)]
pub struct PopplerBackend;

impl PopplerBackend {
    pub fn new() -> Self {
        Self
    }

    pub fn probe_tools() -> PopplerStatus {
        let available = |tool: &str| {
            Command::new(tool)
                .arg("-v")
                .output()
                .map(|_| true)
                .unwrap_or(false)
        };
        PopplerStatus {
            pdfinfo: available(TOOL_PDFINFO),
            pdftoppm: available(TOOL_PDFTOPPM),
            pdftotext: available(TOOL_PDFTOTEXT),
        }
    }

    fn map_io_err(tool: &'static str, source: std::io::Error) -> PdfError {
        if source.kind() == std::io::ErrorKind::NotFound {
            PdfError::ToolMissing(tool)
        } else {
            PdfError::CommandIo { tool, source }
        }
    }
}

impl PdfBackend for PopplerBackend {
    fn page_count(&self, pdf_path: &Path) -> PdfResult<usize> {
        let output = Command::new(TOOL_PDFINFO)
            .arg(pdf_path)
            .output()
            .map_err(|e| Self::map_io_err(TOOL_PDFINFO, e))?;

        if !output.status.success() {
            return Err(PdfError::CommandFailed {
                tool: TOOL_PDFINFO,
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_pdfinfo_pages(&stdout)
    }

    fn render_page(
        &self,
        pdf_path: &Path,
        page: usize,
        dpi: u16,
        out_png: &Path,
    ) -> PdfResult<PathBuf> {
        if page == 0 {
            return Err(PdfError::PageOutOfRange {
                page,
                page_count: 0,
            });
        }
        if let Some(parent) = out_png.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PdfError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        // Render to a unique temp stem in the same directory and atomically rename onto `out_png`
        // so concurrent prefetch and UI renders can never expose or clobber a partial PNG.
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pid = std::process::id();
        let parent = out_png.parent().unwrap_or_else(|| Path::new("."));
        let tmp_stem = parent.join(format!(".tmp-page-{page}-{dpi}-{pid}-{seq}"));
        let tmp_png = tmp_stem.with_extension("png");

        let output = Command::new(TOOL_PDFTOPPM)
            .args([
                "-png",
                "-singlefile",
                "-aa",
                "yes",
                "-aaVector",
                "yes",
                "-r",
                &dpi.to_string(),
                "-f",
                &page.to_string(),
                "-l",
                &page.to_string(),
            ])
            .arg(pdf_path)
            .arg(&tmp_stem)
            .output()
            .map_err(|e| Self::map_io_err(TOOL_PDFTOPPM, e))?;

        if !output.status.success() {
            let _ = std::fs::remove_file(&tmp_png);
            return Err(PdfError::CommandFailed {
                tool: TOOL_PDFTOPPM,
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        std::fs::rename(&tmp_png, out_png).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_png);
            PdfError::Io {
                path: out_png.to_path_buf(),
                source,
            }
        })?;
        Ok(out_png.to_path_buf())
    }

    fn extract_bboxes(&self, pdf_path: &Path) -> PdfResult<Vec<PageBBoxes>> {
        let output = Command::new(TOOL_PDFTOTEXT)
            .arg("-bbox-layout")
            .arg(pdf_path)
            .arg("-")
            .output()
            .map_err(|e| Self::map_io_err(TOOL_PDFTOTEXT, e))?;

        if !output.status.success() {
            return Err(PdfError::CommandFailed {
                tool: TOOL_PDFTOTEXT,
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_bbox_layout_xml(&stdout)
    }

    fn extract_outline(&self, pdf_path: &Path) -> PdfResult<Vec<OutlineEntry>> {
        let output = Command::new(TOOL_PDFTOHTML)
            .args(["-xml", "-i", "-f", "1", "-l", "1", "-stdout"])
            .arg(pdf_path)
            .output()
            .map_err(|e| Self::map_io_err(TOOL_PDFTOHTML, e))?;

        if !output.status.success() {
            return Ok(Vec::new());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_pdftohtml_outline_xml(&stdout))
    }

    fn extract_page_texts(&self, pdf_path: &Path) -> PdfResult<Vec<String>> {
        let output = Command::new(TOOL_PDFTOTEXT)
            .arg(pdf_path)
            .arg("-")
            .output()
            .map_err(|e| Self::map_io_err(TOOL_PDFTOTEXT, e))?;

        if !output.status.success() {
            return Err(PdfError::CommandFailed {
                tool: TOOL_PDFTOTEXT,
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(split_pdftotext_pages(&stdout))
    }

    fn extract_annotations(
        &self,
        pdf_path: &Path,
    ) -> PdfResult<Vec<crate::pdf::ExtractedPdfAnnotation>> {
        crate::pdf::annotations::extract_pdf_annotations(pdf_path)
    }

    fn extract_annotations_report(
        &self,
        pdf_path: &Path,
    ) -> PdfResult<crate::pdf::AnnotationScanReport> {
        crate::pdf::annotations::extract_pdf_annotations_report(pdf_path)
    }
}

/// Splits `pdftotext <pdf> -` output on form-feed (`\x0c`) into per-page text strings.
/// Drops only the trailing empty segment after the final form-feed.
pub fn split_pdftotext_pages(stdout: &str) -> Vec<String> {
    let mut pages: Vec<String> = stdout.split('\x0c').map(str::to_owned).collect();
    if pages.last().is_some_and(|last| last.trim().is_empty()) {
        pages.pop();
    }
    pages
}

/// Parses nested `<outline><item page="N">Title</item>...</outline>` blocks produced by
/// `pdftohtml -xml -i -f 1 -l 1 -stdout`. Returns an empty list if no outline is present.
pub fn parse_pdftohtml_outline_xml(xml: &str) -> Vec<OutlineEntry> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<Vec<OutlineEntry>> = Vec::new();
    let mut in_item = false;
    let mut current_page: usize = 1;
    let mut current_title = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"outline" => stack.push(Vec::new()),
                b"item" if !stack.is_empty() => {
                    in_item = true;
                    current_title.clear();
                    current_page = attr_f64(e, b"page")
                        .ok()
                        .flatten()
                        .map(|n| n.round().max(1.0) as usize)
                        .unwrap_or(1);
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_item => {
                if let Ok(text) = e.unescape() {
                    current_title.push_str(&text);
                }
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                b"item" if in_item => {
                    in_item = false;
                    let title = current_title.trim().to_owned();
                    current_title.clear();
                    if !title.is_empty()
                        && let Some(level) = stack.last_mut()
                    {
                        level.push(OutlineEntry {
                            title,
                            page: current_page.max(1),
                            children: Vec::new(),
                        });
                    }
                }
                b"outline" => {
                    if let Some(children) = stack.pop() {
                        if let Some(parent_level) = stack.last_mut() {
                            if let Some(last_item) = parent_level.last_mut() {
                                last_item.children.extend(children);
                            } else {
                                parent_level.extend(children);
                            }
                        } else {
                            return children;
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    stack.into_iter().next().unwrap_or_default()
}

/// Parses the `Pages:` line from `pdfinfo` output.
pub fn parse_pdfinfo_pages(stdout: &str) -> PdfResult<usize> {
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            return rest
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or(PdfError::InvalidPageCount);
        }
    }
    Err(PdfError::InvalidPageCount)
}

fn attr_f64(
    elem: &quick_xml::events::BytesStart<'_>,
    key: &[u8],
) -> PdfResult<Option<f64>> {
    for attr in elem.attributes() {
        let attr = attr.map_err(|e| PdfError::XmlParse(e.to_string()))?;
        if attr.key.as_ref() == key {
            let val = attr
                .unescape_value()
                .map_err(|e| PdfError::XmlParse(e.to_string()))?;
            let num = val
                .parse::<f64>()
                .map_err(|e| PdfError::XmlParse(format!("invalid float {val:?}: {e}")))?;
            return Ok(Some(num));
        }
    }
    Ok(None)
}

fn parse_norm_rect(
    elem: &quick_xml::events::BytesStart<'_>,
    page_w: f64,
    page_h: f64,
) -> PdfResult<Option<NormalizedRect>> {
    let (Some(x_min), Some(y_min), Some(x_max), Some(y_max)) = (
        attr_f64(elem, b"xMin")?,
        attr_f64(elem, b"yMin")?,
        attr_f64(elem, b"xMax")?,
        attr_f64(elem, b"yMax")?,
    ) else {
        return Ok(None);
    };
    let rect = NormalizedRect::from_page_coords(x_min, y_min, x_max, y_max, page_w, page_h)
        .map_err(|e| PdfError::XmlParse(e.to_string()))?;
    Ok(Some(rect))
}

/// Parses XHTML output produced by `pdftotext -bbox-layout` into normalized page/line/word boxes.
pub fn parse_bbox_layout_xml(xml: &str) -> PdfResult<Vec<PageBBoxes>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut pages = Vec::new();
    let mut current_page: Option<PageBBoxes> = None;
    let mut current_line: Option<LineBox> = None;
    let mut current_word_rect: Option<NormalizedRect> = None;
    let mut current_word_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"page" => {
                    let width_pt = attr_f64(e, b"width")?.unwrap_or(0.0);
                    let height_pt = attr_f64(e, b"height")?.unwrap_or(0.0);
                    current_page = Some(PageBBoxes {
                        page: pages.len() + 1,
                        width_pt,
                        height_pt,
                        lines: Vec::new(),
                    });
                }
                b"line" => {
                    if let Some(page) = &current_page
                        && let Some(rect) = parse_norm_rect(e, page.width_pt, page.height_pt)?
                    {
                        current_line = Some(LineBox {
                            rect,
                            words: Vec::new(),
                        });
                    }
                }
                b"word" => {
                    if let Some(page) = &current_page {
                        current_word_rect = parse_norm_rect(e, page.width_pt, page.height_pt)?;
                        current_word_text.clear();
                    }
                }
                _ => {}
            },
            Ok(Event::Text(e)) => {
                if current_word_rect.is_some() {
                    let text = e
                        .unescape()
                        .map_err(|err| PdfError::XmlParse(err.to_string()))?;
                    current_word_text.push_str(&text);
                }
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                b"word" => {
                    if let Some(rect) = current_word_rect.take() {
                        let trimmed = current_word_text.trim();
                        if !trimmed.is_empty()
                            && let Some(line) = &mut current_line
                        {
                            line.words.push(WordBox {
                                text: trimmed.to_owned(),
                                rect,
                            });
                        }
                    }
                    current_word_text.clear();
                }
                b"line" => {
                    if let Some(line) = current_line.take()
                        && !line.words.is_empty()
                        && let Some(page) = &mut current_page
                    {
                        page.lines.push(line);
                    }
                }
                b"page" => {
                    if let Some(page) = current_page.take() {
                        pages.push(page);
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"page" {
                    let width_pt = attr_f64(e, b"width")?.unwrap_or(0.0);
                    let height_pt = attr_f64(e, b"height")?.unwrap_or(0.0);
                    pages.push(PageBBoxes {
                        page: pages.len() + 1,
                        width_pt,
                        height_pt,
                        lines: Vec::new(),
                    });
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(PdfError::XmlParse(err.to_string())),
            _ => {}
        }
    }

    Ok(pages)
}
