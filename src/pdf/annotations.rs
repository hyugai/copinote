use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::domain::NormalizedRect;
use crate::pdf::{AnnotationScanReport, ExtractedPdfAnnotation, PdfResult};

/// Extracts embedded annotations (`/Underline`, `/Highlight`, `/Squiggly`, `/StrikeOut`,
/// `/Text`, `/FreeText`, and heuristic horizontal `/Line` / `/Ink` strokes) from a PDF file using `lopdf`.
pub fn extract_pdf_annotations(pdf_path: &Path) -> PdfResult<Vec<ExtractedPdfAnnotation>> {
    Ok(extract_pdf_annotations_report(pdf_path)?.annotations)
}

/// Extracts embedded annotations along with unhandled-subtype counts and non-fatal warnings.
pub fn extract_pdf_annotations_report(pdf_path: &Path) -> PdfResult<AnnotationScanReport> {
    let result = extract_pdf_annotations_report_inner(pdf_path);
    crate::pdf::trim_heap();
    result
}

fn extract_pdf_annotations_report_inner(pdf_path: &Path) -> PdfResult<AnnotationScanReport> {
    let mut report = AnnotationScanReport::default();

    let mut doc = match Document::load(pdf_path) {
        Ok(d) => d,
        Err(err) => {
            report.warning = Some(format!("PDF annotation parse failed: {err}"));
            return Ok(report);
        }
    };

    if doc.is_encrypted()
        && let Err(err) = doc.decrypt("")
    {
        report.warning = Some(format!("PDF is password-protected ({err})"));
        return Ok(report);
    }

    for (page_num, page_id) in doc.get_pages() {
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Some(page_box) = resolve_page_box(&doc, page_dict) else {
            continue;
        };
        let rotation = resolve_page_rotation(&doc, page_dict);
        let Ok(annots_obj) = page_dict.get(b"Annots") else {
            continue;
        };
        let Ok((_, annots_resolved)) = doc.dereference(annots_obj) else {
            continue;
        };
        let Ok(annots) = annots_resolved.as_array() else {
            continue;
        };

        for annot_ref in annots {
            let Ok((_, annot_obj)) = doc.dereference(annot_ref) else {
                continue;
            };
            let Ok(annot_dict) = annot_obj.as_dict() else {
                continue;
            };
            let Some(raw_subtype) = annot_dict
                .get(b"Subtype")
                .ok()
                .and_then(|o| doc.dereference(o).ok())
                .and_then(|(_, resolved)| resolved.as_name().ok())
                .map(|name| String::from_utf8_lossy(name).into_owned())
            else {
                continue;
            };

            let rects = match raw_subtype.as_str() {
                "Underline" | "Highlight" | "Squiggly" | "StrikeOut" => {
                    extract_markup_rects(&doc, annot_dict, page_box, rotation)
                }
                "Text" | "FreeText" => {
                    let contents = extract_contents(&doc, annot_dict);
                    if contents.is_empty() {
                        continue;
                    }
                    extract_note_rects(&doc, annot_dict, page_box, rotation)
                }
                "Line" => extract_line_underline_rects(&doc, annot_dict, page_box, rotation),
                "Ink" => extract_ink_underline_rects(&doc, annot_dict, page_box, rotation),
                "Link" | "Popup" => continue,
                other => {
                    *report
                        .unhandled_subtypes
                        .entry(other.to_owned())
                        .or_insert(0) += 1;
                    continue;
                }
            };

            if rects.is_empty() {
                if matches!(raw_subtype.as_str(), "Line" | "Ink") {
                    *report.unhandled_subtypes.entry(raw_subtype).or_insert(0) += 1;
                }
                continue;
            }

            let color = extract_color(&doc, annot_dict);
            let quote = extract_contents(&doc, annot_dict);

            report.annotations.push(ExtractedPdfAnnotation {
                page: page_num as usize,
                subtype: raw_subtype,
                rects,
                quote,
                color,
            });
        }
    }

    Ok(report)
}

fn object_to_f64(obj: &Object) -> Option<f64> {
    match obj {
        Object::Real(v) => Some(*v as f64),
        Object::Integer(v) => Some(*v as f64),
        _ => None,
    }
}

fn object_array_to_f64s(doc: &Document, obj: &Object) -> Option<Vec<f64>> {
    let (_, resolved) = doc.dereference(obj).ok()?;
    let arr = resolved.as_array().ok()?;
    let mut vals = Vec::with_capacity(arr.len());
    for item in arr {
        let (_, item_res) = doc.dereference(item).ok()?;
        vals.push(object_to_f64(item_res)?);
    }
    Some(vals)
}

/// Resolves `(x0, y0, x1, y1)` page bounds from `/CropBox` or `/MediaBox`, walking `/Parent` if inherited.
fn resolve_page_box(doc: &Document, dict: &Dictionary) -> Option<(f64, f64, f64, f64)> {
    for key in [b"CropBox".as_slice(), b"MediaBox".as_slice()] {
        if let Ok(obj) = dict.get(key)
            && let Some(vals) = object_array_to_f64s(doc, obj)
            && vals.len() == 4
        {
            let x0 = vals[0].min(vals[2]);
            let y0 = vals[1].min(vals[3]);
            let x1 = vals[0].max(vals[2]);
            let y1 = vals[1].max(vals[3]);
            if x1 > x0 && y1 > y0 {
                return Some((x0, y0, x1, y1));
            }
        }
    }

    let parent_id: ObjectId = dict.get(b"Parent").ok()?.as_reference().ok()?;
    let parent_dict = doc.get_dictionary(parent_id).ok()?;
    resolve_page_box(doc, parent_dict)
}

/// Resolves page `/Rotate` in degrees normalized to `{0, 90, 180, 270}`, walking `/Parent` if inherited.
fn resolve_page_rotation(doc: &Document, dict: &Dictionary) -> i64 {
    if let Ok(obj) = dict.get(b"Rotate")
        && let Ok((_, resolved)) = doc.dereference(obj)
        && let Some(deg) = object_to_f64(resolved)
    {
        let normalized = (deg.round() as i64).rem_euclid(360);
        return (normalized / 90) * 90;
    }

    if let Ok(parent_obj) = dict.get(b"Parent")
        && let Ok(parent_id) = parent_obj.as_reference()
        && let Ok(parent_dict) = doc.get_dictionary(parent_id)
    {
        return resolve_page_rotation(doc, parent_dict);
    }
    0
}

/// Maps a PDF point `(x, y)` (bottom-left origin) into displayed normalized top-left `[0.0, 1.0]`.
pub fn pdf_point_to_norm(
    x: f64,
    y: f64,
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Option<(f64, f64)> {
    let (bx0, by0, bx1, by1) = page_box;
    let pw = bx1 - bx0;
    let ph = by1 - by0;
    if pw <= 0.0 || ph <= 0.0 {
        return None;
    }
    let u = ((x - bx0) / pw).clamp(0.0, 1.0);
    let v = ((by1 - y) / ph).clamp(0.0, 1.0);
    let (nx, ny) = match rotation.rem_euclid(360) {
        90 => (1.0 - v, u),
        180 => (1.0 - u, 1.0 - v),
        270 => (v, 1.0 - u),
        _ => (u, v),
    };
    Some((nx.clamp(0.0, 1.0), ny.clamp(0.0, 1.0)))
}

fn extract_markup_rects(
    doc: &Document,
    annot_dict: &Dictionary,
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Vec<NormalizedRect> {
    if let Ok(obj) = annot_dict.get(b"QuadPoints")
        && let Some(vals) = object_array_to_f64s(doc, obj)
    {
        let rects = quad_points_to_rects_rotated(&vals, page_box, rotation);
        if !rects.is_empty() {
            return rects;
        }
    }

    if let Ok(obj) = annot_dict.get(b"Rect")
        && let Some(vals) = object_array_to_f64s(doc, obj)
        && let Some(rect) = pdf_rect_to_norm_rect_rotated(&vals, page_box, rotation)
    {
        return vec![rect];
    }

    Vec::new()
}

fn extract_note_rects(
    doc: &Document,
    annot_dict: &Dictionary,
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Vec<NormalizedRect> {
    if let Ok(obj) = annot_dict.get(b"Rect")
        && let Some(vals) = object_array_to_f64s(doc, obj)
        && let Some(rect) = pdf_rect_to_norm_rect_rotated(&vals, page_box, rotation)
    {
        return vec![rect];
    }
    Vec::new()
}

/// Heuristic for `/Line` annotations drawn horizontally as underlines.
/// Accepts lines whose horizontal span `dx >= 0.02` and vertical drift `dy <= max(dx * 0.15, 0.015)`.
pub fn line_endpoints_to_underline_rect(
    coords: &[f64],
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Option<NormalizedRect> {
    if coords.len() != 4 {
        return None;
    }
    let (x0, y0) = pdf_point_to_norm(coords[0], coords[1], page_box, rotation)?;
    let (x1, y1) = pdf_point_to_norm(coords[2], coords[3], page_box, rotation)?;
    let min_x = x0.min(x1);
    let max_x = x0.max(x1);
    let min_y = y0.min(y1);
    let max_y = y0.max(y1);
    let dx = max_x - min_x;
    let dy = max_y - min_y;
    if dx >= 0.02 && dy <= (dx * 0.15).max(0.015) {
        NormalizedRect::new(min_x, min_y, max_x, max_y).ok()
    } else {
        None
    }
}

fn extract_line_underline_rects(
    doc: &Document,
    annot_dict: &Dictionary,
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Vec<NormalizedRect> {
    if let Ok(obj) = annot_dict.get(b"L")
        && let Some(vals) = object_array_to_f64s(doc, obj)
        && let Some(rect) = line_endpoints_to_underline_rect(&vals, page_box, rotation)
    {
        return vec![rect];
    }
    if let Ok(obj) = annot_dict.get(b"Rect")
        && let Some(vals) = object_array_to_f64s(doc, obj)
        && let Some(rect) = pdf_rect_to_norm_rect_rotated(&vals, page_box, rotation)
    {
        let dx = rect.x1 - rect.x0;
        let dy = rect.y1 - rect.y0;
        if dx >= 0.02 && dy <= (dx * 0.15).max(0.015) {
            return vec![rect];
        }
    }
    Vec::new()
}

/// Heuristic for a single `/Ink` stroke drawn roughly horizontally as an underline.
/// Accepts strokes with `dx >= 0.02` and `dy <= max(dx * 0.20, 0.018)`.
pub fn ink_stroke_to_underline_rect(
    stroke_coords: &[f64],
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Option<NormalizedRect> {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut count = 0usize;

    for pair in stroke_coords.chunks_exact(2) {
        if let Some((nx, ny)) = pdf_point_to_norm(pair[0], pair[1], page_box, rotation) {
            min_x = min_x.min(nx);
            max_x = max_x.max(nx);
            min_y = min_y.min(ny);
            max_y = max_y.max(ny);
            count += 1;
        }
    }

    if count < 2 {
        return None;
    }
    let dx = max_x - min_x;
    let dy = max_y - min_y;
    if dx >= 0.02 && dy <= (dx * 0.20).max(0.018) {
        NormalizedRect::new(min_x, min_y, max_x, max_y).ok()
    } else {
        None
    }
}

fn extract_ink_underline_rects(
    doc: &Document,
    annot_dict: &Dictionary,
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Vec<NormalizedRect> {
    let Ok(obj) = annot_dict.get(b"InkList") else {
        return Vec::new();
    };
    let Ok((_, resolved)) = doc.dereference(obj) else {
        return Vec::new();
    };
    let Ok(strokes) = resolved.as_array() else {
        return Vec::new();
    };

    let mut rects = Vec::new();
    for stroke in strokes {
        if let Some(coords) = object_array_to_f64s(doc, stroke)
            && let Some(rect) = ink_stroke_to_underline_rect(&coords, page_box, rotation)
        {
            rects.push(rect);
        }
    }
    rects
}

/// Converts PDF `/QuadPoints` (groups of 8 floats, bottom-left origin) into normalized
/// top-left `[0.0, 1.0]` rectangles (one per line segment) assuming rotation `0`.
pub fn quad_points_to_rects(quads: &[f64], page_box: (f64, f64, f64, f64)) -> Vec<NormalizedRect> {
    quad_points_to_rects_rotated(quads, page_box, 0)
}

/// Converts PDF `/QuadPoints` into normalized top-left rectangles accounting for page `/Rotate`.
pub fn quad_points_to_rects_rotated(
    quads: &[f64],
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Vec<NormalizedRect> {
    let mut rects = Vec::new();
    for chunk in quads.chunks_exact(8) {
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut ok = true;

        for pair in chunk.chunks_exact(2) {
            if let Some((nx, ny)) = pdf_point_to_norm(pair[0], pair[1], page_box, rotation) {
                min_x = min_x.min(nx);
                max_x = max_x.max(nx);
                min_y = min_y.min(ny);
                max_y = max_y.max(ny);
            } else {
                ok = false;
                break;
            }
        }
        if ok && let Ok(rect) = NormalizedRect::new(min_x, min_y, max_x, max_y) {
            rects.push(rect);
        }
    }
    rects
}

/// Converts a PDF `/Rect [x0, y0, x1, y1]` (bottom-left origin) into a normalized top-left rect
/// assuming rotation `0`.
pub fn pdf_rect_to_norm_rect(rect: &[f64], page_box: (f64, f64, f64, f64)) -> Option<NormalizedRect> {
    pdf_rect_to_norm_rect_rotated(rect, page_box, 0)
}

/// Converts a PDF `/Rect [x0, y0, x1, y1]` into a normalized top-left rect accounting for `/Rotate`.
pub fn pdf_rect_to_norm_rect_rotated(
    rect: &[f64],
    page_box: (f64, f64, f64, f64),
    rotation: i64,
) -> Option<NormalizedRect> {
    if rect.len() != 4 {
        return None;
    }
    let (x0, y0) = pdf_point_to_norm(rect[0], rect[1], page_box, rotation)?;
    let (x1, y1) = pdf_point_to_norm(rect[2], rect[3], page_box, rotation)?;
    NormalizedRect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)).ok()
}

fn extract_color(doc: &Document, annot_dict: &Dictionary) -> String {
    if let Ok(obj) = annot_dict.get(b"C")
        && let Some(vals) = object_array_to_f64s(doc, obj)
    {
        return nearest_underline_color(&vals).to_owned();
    }
    "red".to_owned()
}

/// Maps a PDF `/C` RGB array (`0.0..=1.0`) to the nearest Copinote underline color name.
pub fn nearest_underline_color(rgb: &[f64]) -> &'static str {
    if rgb.len() < 3 {
        return "red";
    }
    let (r, g, b) = (
        rgb[0].clamp(0.0, 1.0),
        rgb[1].clamp(0.0, 1.0),
        rgb[2].clamp(0.0, 1.0),
    );
    let palette: [(&str, f64, f64, f64); 6] = [
        ("yellow", 1.0, 0.9, 0.0),
        ("green", 0.0, 0.85, 0.2),
        ("cyan", 0.0, 0.85, 0.95),
        ("blue", 0.1, 0.4, 1.0),
        ("magenta", 0.9, 0.2, 0.85),
        ("red", 1.0, 0.2, 0.2),
    ];
    palette
        .into_iter()
        .min_by(|a, b_item| {
            let da = (r - a.1).powi(2) + (g - a.2).powi(2) + (b - a.3).powi(2);
            let db = (r - b_item.1).powi(2) + (g - b_item.2).powi(2) + (b - b_item.3).powi(2);
            da.total_cmp(&db)
        })
        .map(|(name, _, _, _)| name)
        .unwrap_or("red")
}

fn extract_contents(doc: &Document, annot_dict: &Dictionary) -> String {
    let Ok(obj) = annot_dict.get(b"Contents") else {
        return String::new();
    };
    let Ok((_, resolved)) = doc.dereference(obj) else {
        return String::new();
    };
    let Ok(bytes) = resolved.as_str() else {
        return String::new();
    };
    decode_pdf_text_string(bytes).trim().to_owned()
}

/// Decodes a PDF text string (UTF-16BE BOM, UTF-16LE BOM, UTF-8, or PDFDocEncoding/Latin-1).
pub fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return char::decode_utf16(units)
            .map(|r| r.unwrap_or('\u{FFFD}'))
            .collect();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return char::decode_utf16(units)
            .map(|r| r.unwrap_or('\u{FFFD}'))
            .collect();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    bytes
        .iter()
        .map(|&b| match b {
            0x80 => '\u{2022}',
            0x85 => '\u{2026}',
            0x8A => '\u{2014}',
            0x8B => '\u{2013}',
            0x8E => '\u{201C}',
            0x8F => '\u{201D}',
            0x90 => '\u{2018}',
            0x91 => '\u{2019}',
            other => other as char,
        })
        .collect()
}
