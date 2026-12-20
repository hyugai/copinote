use std::env;

use icy_sixel::{
    DiffusionMethod, MethodForLargest, MethodForRep, PixelFormat, Quality, sixel_string,
};
use image::DynamicImage;
use image::imageops::FilterType;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;

/// Pre-encoded fast Sixel payload with its exact target cell area.
#[derive(Debug, Clone)]
pub struct FastSixel {
    pub data: String,
    pub area: Rect,
}

impl FastSixel {
    /// Resizes `image` to fit `area` (in pixels using `font_size`) with `FilterType::CatmullRom`,
    /// applies a mild `unsharpen(0.6, 8)` pass when downscaling for crisp text, clamps height to
    /// a multiple of 6 pixels so Sixel bands never overflow the pane bottom, and encodes with
    /// `icy_sixel` (`DiffusionMethod::None`, `Quality::LOW`) for accurate adaptive 256 colors
    /// without Stucki dithering noise or lag.
    pub fn from_image(
        image: &DynamicImage,
        area: Rect,
        font_size: (u16, u16),
        use_tmux_passthrough: bool,
    ) -> Self {
        let font_w = font_size.0.max(1) as u32;
        let font_h = font_size.1.max(1) as u32;
        let max_w = (area.width as u32).saturating_mul(font_w).max(1);
        let raw_max_h = (area.height as u32).saturating_mul(font_h).max(1);
        // Clamp down to whole 6-row Sixel bands so output never spills past the bottom border.
        let max_h = if raw_max_h >= 6 {
            (raw_max_h / 6) * 6
        } else {
            raw_max_h
        };

        let src_w = image.width().max(1);
        let src_h = image.height().max(1);
        let (target_w, raw_target_h) = fit_dimensions(src_w, src_h, max_w, max_h);
        let target_h = if raw_target_h >= 6 {
            (raw_target_h / 6) * 6
        } else {
            raw_target_h
        };

        let resized = if target_w == src_w && target_h == src_h {
            image.to_rgb8()
        } else {
            let scaled = image.resize_exact(target_w, target_h, FilterType::CatmullRom);
            if target_w < src_w || target_h < src_h {
                scaled.unsharpen(0.6, 8).to_rgb8()
            } else {
                scaled.to_rgb8()
            }
        };

        let draw_cols = target_w.div_ceil(font_w).min(area.width as u32) as u16;
        let draw_rows = target_h.div_ceil(font_h).min(area.height as u32) as u16;
        let data = encode_rgb8_fast_sixel(resized.as_raw(), target_w, target_h, use_tmux_passthrough);

        Self {
            data,
            area: Rect::new(area.x, area.y, draw_cols, draw_rows),
        }
    }
}

/// Ratatui widget that writes a pre-encoded `FastSixel` into the first cell of its rect
/// and marks covered cells as skipped (matching `ratatui-image`'s Sixel layout contract).
pub struct FastSixelWidget<'a> {
    sixel: &'a FastSixel,
}

impl<'a> FastSixelWidget<'a> {
    pub fn new(sixel: &'a FastSixel) -> Self {
        Self { sixel }
    }
}

impl Widget for FastSixelWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0
            || area.height == 0
            || self.sixel.area.width == 0
            || self.sixel.area.height == 0
        {
            return;
        }
        let draw_w = self.sixel.area.width.min(area.width);
        let draw_h = self.sixel.area.height.min(area.height);
        let render_area = Rect::new(area.x, area.y, draw_w, draw_h);

        if let Some(cell) = buf.cell_mut((render_area.x, render_area.y)) {
            cell.set_symbol(&self.sixel.data);
        }
        let mut first = true;
        for y in render_area.top()..render_area.bottom() {
            for x in render_area.left()..render_area.right() {
                if first {
                    first = false;
                    continue;
                }
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_skip(true);
                }
            }
        }
    }
}

/// Parses `COPINOTE_TMUX_PASSTHROUGH` (`1`/`true`/`yes`/`on` enables passthrough).
/// Defaults to `false` so modern `tmux` (3.3+/3.8) clips raw Sixel strictly inside the pane.
pub fn parse_tmux_passthrough(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Returns whether Sixel output should be wrapped in `\x1bPtmux;...\x1b\\` passthrough.
pub fn should_use_tmux_passthrough() -> bool {
    env::var("COPINOTE_TMUX_PASSTHROUGH")
        .ok()
        .is_some_and(|v| parse_tmux_passthrough(&v))
}

/// Wraps a raw Sixel DCS sequence for `tmux` passthrough (`allow-passthrough on`).
pub fn wrap_tmux_passthrough(sixel: &str) -> String {
    let mut out = String::with_capacity(sixel.len() + 16);
    out.push_str("\x1bPtmux;");
    for ch in sixel.chars() {
        if ch == '\x1b' {
            out.push_str("\x1b\x1b");
        } else {
            out.push(ch);
        }
    }
    out.push_str("\x1b\\");
    out
}

fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let w = (src_w as f64 * scale).round().clamp(1.0, max_w as f64) as u32;
    let h = (src_h as f64 * scale).round().clamp(1.0, max_h as f64) as u32;
    (w, h)
}

/// Encodes an RGB888 buffer into a full-color, dither-free Sixel string using `icy_sixel`.
pub fn encode_rgb8_fast_sixel(
    rgb: &[u8],
    width: u32,
    height: u32,
    use_tmux_passthrough: bool,
) -> String {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return String::new();
    }

    let Ok(out) = sixel_string(
        rgb,
        width as i32,
        height as i32,
        PixelFormat::RGB888,
        DiffusionMethod::None,
        MethodForLargest::Auto,
        MethodForRep::Auto,
        Quality::LOW,
    ) else {
        return String::new();
    };

    if use_tmux_passthrough {
        wrap_tmux_passthrough(&out)
    } else {
        out
    }
}
