use image::{DynamicImage, Rgba, RgbaImage};

use crate::domain::{NormalizedRect, Underline};

pub const DEFAULT_UNDERLINE_THICKNESS: u32 = 3;
pub const ACTIVE_UNDERLINE_THICKNESS: u32 = 5;

pub fn color_from_name(name: &str) -> Rgba<u8> {
    match name.to_ascii_lowercase().as_str() {
        "yellow" => Rgba([230, 180, 0, 255]),
        "cyan" => Rgba([0, 180, 220, 255]),
        "green" => Rgba([40, 180, 80, 255]),
        "red" => Rgba([220, 60, 60, 255]),
        "magenta" => Rgba([200, 70, 200, 255]),
        _ => Rgba([230, 180, 0, 255]),
    }
}

/// Draws a solid horizontal underline along the bottom edge (`y1`) of `rect`.
pub fn draw_underline_rect(
    img: &mut RgbaImage,
    rect: NormalizedRect,
    color: Rgba<u8>,
    thickness: u32,
) {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    let (x0, _y0, x1, y1) = rect.to_pixels(w, h);
    let x_start = x0.min(w - 1);
    let x_end = x1.min(w - 1);
    let y_base = y1.min(h - 1);
    let half = thickness / 2;

    for dy in 0..thickness {
        let y = y_base
            .saturating_add(dy)
            .saturating_sub(half)
            .min(h - 1);
        for x in x_start..=x_end {
            img.put_pixel(x, y, color);
        }
    }
}

/// Alpha-blends a translucent highlight box over `rect` (used for annotate cursor/selection).
pub fn draw_highlight_rect(img: &mut RgbaImage, rect: NormalizedRect, color: Rgba<u8>) {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    let (x0, y0, x1, y1) = rect.to_pixels(w, h);
    let alpha = color[3] as f32 / 255.0;
    let inv = 1.0 - alpha;

    for y in y0.min(h - 1)..=y1.min(h - 1) {
        for x in x0.min(w - 1)..=x1.min(w - 1) {
            let px = img.get_pixel(x, y);
            let blend = |src: u8, dst: u8| -> u8 {
                ((src as f32 * alpha) + (dst as f32 * inv)).round().clamp(0.0, 255.0) as u8
            };
            img.put_pixel(
                x,
                y,
                Rgba([
                    blend(color[0], px[0]),
                    blend(color[1], px[1]),
                    blend(color[2], px[2]),
                    255,
                ]),
            );
        }
    }
}

/// Consumes `base`, drawing `underlines` directly onto it without cloning when possible.
/// If `active_id` matches an underline, it is drawn thicker and brighter.
pub fn apply_underlines_into(
    base: DynamicImage,
    underlines: &[&Underline],
    active_id: Option<&str>,
) -> DynamicImage {
    if underlines.is_empty() {
        return base;
    }

    let mut rgba = base.into_rgba8();
    paint_underlines(&mut rgba, underlines, active_id);
    DynamicImage::ImageRgba8(rgba)
}

/// Returns a new image with all `underlines` composited onto `base`.
/// If `active_id` matches an underline, it is drawn thicker and brighter.
pub fn apply_underlines(
    base: &DynamicImage,
    underlines: &[&Underline],
    active_id: Option<&str>,
) -> DynamicImage {
    if underlines.is_empty() {
        return base.clone();
    }

    let mut rgba = base.to_rgba8();
    paint_underlines(&mut rgba, underlines, active_id);
    DynamicImage::ImageRgba8(rgba)
}

fn paint_underlines(rgba: &mut RgbaImage, underlines: &[&Underline], active_id: Option<&str>) {
    for ul in underlines {
        let is_active = active_id == Some(ul.id.as_str());
        let color = if is_active {
            Rgba([255, 110, 0, 255])
        } else {
            color_from_name(&ul.color)
        };
        let thickness = if is_active {
            ACTIVE_UNDERLINE_THICKNESS
        } else {
            DEFAULT_UNDERLINE_THICKNESS
        };
        for rect in &ul.rects {
            draw_underline_rect(rgba, *rect, color, thickness);
        }
    }
}
