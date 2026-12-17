//! Rasteriser: supersampled RGB canvas -> downsampled PNG (pure Rust).

use std::io::Write;
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};

use crate::font_data::{GLYPHS_BOLD, GLYPHS_REGULAR, GLYPH_ADVANCE, GLYPH_H, GLYPH_W};
use crate::{
    stack_label_rects, Analysis, Annotation, ChartError, ChartPoint, ChartStyle, Detected,
    LabelRect, LineStyle, Result, ChartSpec, Bar,
};

const SS: i32 = 2; // supersampling factor
const BG: [u8; 3] = [16, 19, 26];
const PLOT_BG: [u8; 3] = [22, 27, 38];
const GRID: [u8; 3] = [35, 43, 58];
const BORDER: [u8; 3] = [43, 53, 72];
const UP: [u8; 3] = [38, 166, 154];
const DOWN: [u8; 3] = [239, 83, 80];
const TEXT: [u8; 3] = [226, 232, 240];
const MUTED: [u8; 3] = [148, 163, 184];
const CHIP_BG: [u8; 3] = [31, 39, 53];
// Hark reference palette (hark_chart.py): BG/PANEL/GRID/TXT + accents.
const HARK_BG: [u8; 3] = [13, 17, 23]; // #0d1117
const HARK_PANEL: [u8; 3] = [19, 26, 36]; // #131a24
const HARK_GRID: [u8; 3] = [34, 43, 56]; // #222b38
const HARK_TEXT: [u8; 3] = [201, 209, 217]; // #c9d1d9
const HARK_MUTED: [u8; 3] = [139, 148, 158]; // #8b949e
const HARK_LAVENDER: [u8; 3] = [179, 157, 219]; // #b39ddb
const HARK_LH: [u8; 3] = [255, 183, 77]; // #ffb74d
const HARK_BOS: [u8; 3] = [255, 152, 0]; // #ff9800
const HARK_ENTRY: [u8; 3] = [100, 181, 246]; // #64b5f6
// Target style palette (matches TARGET-GBPUSD-smc.png).
const TARGET_BG: [u8; 3] = [15, 17, 21]; // #0f1115
const TARGET_GRID: [u8; 3] = [29, 30, 30]; // #1d1e1e
const TARGET_BORDER: [u8; 3] = [51, 51, 51]; // #333333
const TARGET_TEXT: [u8; 3] = [187, 187, 187]; // #bbbbbb
const TARGET_WHITE: [u8; 3] = [255, 255, 255];
const TARGET_TREND: [u8; 3] = [255, 193, 7]; // #ffc107
const TARGET_LH: [u8; 3] = [255, 179, 0]; // #ffb300
const TARGET_ENTRY: [u8; 3] = [66, 165, 245]; // #42a5f5
const TARGET_GREEN: [u8; 3] = [102, 187, 106]; // #66bb6a
const TARGET_LEGEND_BG: [u8; 3] = [23, 26, 32]; // #171a20
const TARGET_LEGEND_BORDER: [u8; 3] = [131, 131, 133]; // #838385
const TARGET_ZONE_SUPPLY_TEXT: [u8; 3] = [255, 138, 128]; // #ff8a80
const TARGET_ZONE_DEMAND_TEXT: [u8; 3] = [165, 214, 167]; // #a5d6a7
const TARGET_BOS_TEXT: [u8; 3] = [224, 224, 224]; // #e0e0e0

static TARGET_FONT_REGULAR: OnceLock<Font> = OnceLock::new();
static TARGET_FONT_BOLD: OnceLock<Font> = OnceLock::new();

fn target_font(bold: bool) -> &'static Font {
    let cell = if bold {
        &TARGET_FONT_BOLD
    } else {
        &TARGET_FONT_REGULAR
    };
    cell.get_or_init(|| {
        let bytes: &'static [u8] = if bold {
            include_bytes!("../fonts/DejaVuSans-Bold.ttf")
        } else {
            include_bytes!("../fonts/DejaVuSans.ttf")
        };
        Font::from_bytes(bytes, FontSettings::default())
            .expect("embedded DejaVu Sans font parses")
    })
}

fn target_text_width(text: &str, size: f64, bold: bool) -> f64 {
    let font = target_font(bold);
    let clean = sanitize_label(text);
    clean
        .chars()
        .map(|ch| font.metrics(ch, size as f32).advance_width as f64)
        .sum()
}

fn target_line_h(size: f64) -> f64 {
    size * 1.2
}

fn parse_color(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim();
    let named: Option<[u8; 3]> = match s.to_ascii_lowercase().as_str() {
        "green" | "lime" => Some([34, 197, 94]),
        "red" => Some([239, 68, 68]),
        "blue" => Some([59, 130, 246]),
        "yellow" => Some([250, 204, 21]),
        "orange" => Some([251, 146, 60]),
        "purple" | "violet" => Some([167, 139, 250]),
        "cyan" | "teal" => Some([45, 212, 191]),
        "pink" | "magenta" => Some([236, 72, 153]),
        "white" => Some([255, 255, 255]),
        "black" => Some([0, 0, 0]),
        "gray" | "grey" => Some([156, 163, 175]),
        "brown" => Some([180, 83, 9]),
        _ => None,
    };
    if let Some(c) = named {
        return Some(c);
    }
    let hex = s.strip_prefix('#').unwrap_or(s);
    let parse2 = |h: &str| u8::from_str_radix(h, 16).ok();
    match hex.len() {
        3 => {
            let r = parse2(&hex[0..1])?;
            let g = parse2(&hex[1..2])?;
            let b = parse2(&hex[2..3])?;
            Some([r * 17, g * 17, b * 17])
        }
        6 => Some([parse2(&hex[0..2])?, parse2(&hex[2..4])?, parse2(&hex[4..6])?]),
        _ => None,
    }
}

fn col(raw: &Option<String>, fallback: [u8; 3]) -> [u8; 3] {
    raw.as_deref()
        .and_then(parse_color)
        .unwrap_or(fallback)
}

struct Canvas {
    w: i32, // internal px
    h: i32,
    px: Vec<[u8; 3]>,
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Canvas {
    fn new(w: i32, h: i32, bg: [u8; 3]) -> Self {
        Self {
            w,
            h,
            px: vec![bg; (w.max(0) * h.max(0)) as usize],
        }
    }

    fn set(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            let idx = (y * self.w + x) as usize;
            self.px[idx] = c;
        }
    }

    fn blend(&mut self, x: i32, y: i32, c: [u8; 3], alpha: f64) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            let idx = (y * self.w + x) as usize;
            let a = alpha.clamp(0.0, 1.0);
            let dst = self.px[idx];
            self.px[idx] = [
                (c[0] as f64 * a + dst[0] as f64 * (1.0 - a)).round() as u8,
                (c[1] as f64 * a + dst[1] as f64 * (1.0 - a)).round() as u8,
                (c[2] as f64 * a + dst[2] as f64 * (1.0 - a)).round() as u8,
            ];
        }
    }

    /// Fill final-coordinate rect [x0,y0,x1,y1).
    fn fill(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3]) {
        let (ix0, iy0, ix1, iy1) = (
            (x0 * SS as f64) as i32,
            (y0 * SS as f64) as i32,
            (x1 * SS as f64).ceil() as i32,
            (y1 * SS as f64).ceil() as i32,
        );
        for y in iy0.max(0)..iy1.min(self.h) {
            for x in ix0.max(0)..ix1.min(self.w) {
                self.set(x, y, c);
            }
        }
    }

    fn fill_alpha(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3], alpha: f64) {
        let (ix0, iy0, ix1, iy1) = (
            (x0 * SS as f64) as i32,
            (y0 * SS as f64) as i32,
            (x1 * SS as f64).ceil() as i32,
            (y1 * SS as f64).ceil() as i32,
        );
        for y in iy0.max(0)..iy1.min(self.h) {
            for x in ix0.max(0)..ix1.min(self.w) {
                self.blend(x, y, c, alpha);
            }
        }
    }

    fn disc(&mut self, cx: f64, cy: f64, r_final: f64, c: [u8; 3]) {
        let (cx, cy, r) = (cx * SS as f64, cy * SS as f64, r_final * SS as f64);
        let (x0, y0) = ((cx - r) as i32, (cy - r) as i32);
        let (x1, y1) = ((cx + r).ceil() as i32, (cy + r).ceil() as i32);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                if dx * dx + dy * dy <= r * r {
                    self.set(x, y, c);
                }
            }
        }
    }

    /// Line in final coords; `style` dashed/dotted patterns along length.
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3], thick: f64, style: LineStyle) {
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        if !len.is_finite() || len <= 0.0 {
            self.disc(x0, y0, thick * 0.5, c);
            return;
        }
        let steps = (len * SS as f64).ceil().max(1.0) as i64;
        let r = (thick * 0.5).max(0.5);
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let d = t * len;
            let on = match style {
                LineStyle::Solid => true,
                LineStyle::Dashed => (d % 16.0) < 10.0,
                LineStyle::Dotted => (d % 6.0) < 2.5,
            };
            if on {
                self.disc(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, r, c);
            }
        }
    }

    fn text_width_final(text: &str, scale: i32) -> f64 {
        sanitize_label(text).chars().count() as f64 * GLYPH_ADVANCE as f64 * scale as f64
            / SS as f64
    }

    /// Draw text with top-left at final (x, y) adjusted by `align`.
    /// Returns drawn width (final px). Glyphs outside ASCII render as '?'.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f64, y: f64, text: &str, scale: i32, c: [u8; 3], bold: bool, align: Align) {
        let clean = sanitize_label(text);
        let text = clean.as_str();
        let width = Self::text_width_final(text, scale);
        let mut start_x = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        let max_x = self.w as f64 / SS as f64 - 2.0;
        if start_x + width > max_x {
            start_x = (max_x - width).max(1.0);
        }
        if start_x < 1.0 {
            start_x = 1.0;
        }
        let scale = scale.max(1);
        for (ci, raw_ch) in text.chars().enumerate() {
            let ch = if raw_ch.is_ascii() && (' '..='~').contains(&raw_ch) {
                raw_ch
            } else {
                '?'
            };
            let glyph = if bold {
                &GLYPHS_BOLD[(ch as u8 - 32) as usize]
            } else {
                &GLYPHS_REGULAR[(ch as u8 - 32) as usize]
            };
            let gx = start_x + ci as f64 * GLYPH_ADVANCE as f64 * scale as f64 / SS as f64;
            let base_x = (gx * SS as f64) as i32;
            let base_y = (y * SS as f64) as i32;
            for row in 0..GLYPH_H {
                let bits = glyph[row as usize];
                if bits == 0 {
                    continue;
                }
                for col_i in 0..GLYPH_W {
                    if bits & (1u32 << (GLYPH_W - 1 - col_i)) != 0 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                self.set(base_x + col_i * scale + dx, base_y + row * scale + dy, c);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Text on a filled chip at an exact (already de-overlapped) rect.
    fn chip_at(&mut self, rect: &LabelRect, text: &str, scale: i32, fg: [u8; 3]) {
        self.fill(rect.x, rect.y, rect.x1(), rect.y1(), CHIP_BG);
        // left accent bar
        self.fill(rect.x, rect.y, rect.x + 2.0, rect.y1(), fg);
        self.text(
            rect.x + 6.0,
            rect.y + 2.0,
            text,
            scale,
            fg,
            false,
            Align::Left,
        );
    }

    /// Hark-style chip: `bg` fill, 1px `fg` border, `fg` text (matplotlib
    /// `bbox=dict(fc=BG, ec=c, lw=0.6, pad=2)`).
    fn chip_bordered(&mut self, rect: &LabelRect, text: &str, fg: [u8; 3], bg: [u8; 3]) {
        self.fill(rect.x, rect.y, rect.x1(), rect.y1(), bg);
        self.line(rect.x, rect.y, rect.x1(), rect.y, fg, 1.0, LineStyle::Solid);
        self.line(rect.x, rect.y1(), rect.x1(), rect.y1(), fg, 1.0, LineStyle::Solid);
        self.line(rect.x, rect.y, rect.x, rect.y1(), fg, 1.0, LineStyle::Solid);
        self.line(rect.x1(), rect.y, rect.x1(), rect.y1(), fg, 1.0, LineStyle::Solid);
        self.text(rect.x + 3.0, rect.y + 2.0, text, 1, fg, false, Align::Left);
    }

    /// Draw text with the embedded proportional TTF at final coordinates.
    /// `y` is the top of the line box; returns the drawn advance width.
    #[allow(clippy::too_many_arguments)]
    fn ttf_text(
        &mut self,
        x: f64,
        y: f64,
        text: &str,
        size: f64,
        c: [u8; 3],
        bold: bool,
        align: Align,
    ) -> f64 {
        let font = target_font(bold);
        let clean = sanitize_label(text);
        let text = clean.as_str();
        let width = target_text_width(text, size, bold);
        let start_x = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        let px = (size * SS as f64) as f32;
        let ascent = font
            .horizontal_line_metrics(px)
            .map_or(px as f64 * 0.8, |m| m.ascent as f64);
        let baseline = y * SS as f64 + ascent;
        let mut pen = start_x * SS as f64;
        for ch in text.chars() {
            let (m, bitmap) = font.rasterize(ch, px);
            if m.width > 0 && m.height > 0 {
                let gx = pen.round() as i32 + m.xmin;
                let gy = (baseline - m.ymin as f64 - m.height as f64).round() as i32;
                for row in 0..m.height {
                    for col in 0..m.width {
                        let cov = bitmap[row * m.width + col];
                        if cov > 0 {
                            self.blend(
                                gx + col as i32,
                                gy + row as i32,
                                c,
                                cov as f64 / 255.0,
                            );
                        }
                    }
                }
            }
            pen += m.advance_width as f64;
        }
        width
    }

    fn to_rgb_rows(&self) -> Vec<u8> {
        // Box-downsample SSxSS -> final RGB rows (each row prefixed by 0).
        let fw = (self.w / SS).max(1);
        let fh = (self.h / SS).max(1);
        let mut out = Vec::with_capacity((fw as usize * 3 + 1) * fh as usize);
        for y in 0..fh {
            out.push(0u8);
            for x in 0..fw {
                let mut acc = [0u32; 3];
                for dy in 0..SS {
                    for dx in 0..SS {
                        let p = self.px[((y * SS + dy) * self.w + (x * SS + dx)) as usize];
                        acc[0] += p[0] as u32;
                        acc[1] += p[1] as u32;
                        acc[2] += p[2] as u32;
                    }
                }
                let n = (SS * SS) as u32;
                out.push((acc[0] / n) as u8);
                out.push((acc[1] / n) as u8);
                out.push((acc[2] / n) as u8);
            }
        }
        out
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut crc = i as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
        *entry = crc;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

fn encode_png(rgb_rows: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut compressed = Vec::new();
    {
        let mut enc = flate2::write::ZlibEncoder::new(
            &mut compressed,
            flate2::Compression::fast(),
        );
        enc.write_all(rgb_rows)
            .map_err(|e| ChartError::Render(e.to_string()))?;
        enc.finish()
            .map_err(|e| ChartError::Render(e.to_string()))?;
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // colour type RGB
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &compressed);
    png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn fmt_price(symbol: &str, price: f64) -> String {
    crate::fmt_price(symbol, price)
}

/// Chip size (final px) for a text at `scale`: text width + padding/accent,
/// glyph height + vertical padding.
fn chip_size(text: &str, scale: i32) -> (f64, f64) {
    let tw = Canvas::text_width_final(text, scale);
    let th = GLYPH_H as f64 * scale as f64 / SS as f64;
    (tw + 10.0, th + 4.0)
}

/// Make label text safely drawable: ASCII printable kept, common punctuation
/// mapped to ASCII (`-`, `->`, `<-`), anything else dropped (never `?`).
pub(crate) fn sanitize_label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{00B7}' | '\u{2022}' | '\u{2014}' | '\u{2013}' | '\u{2015}' => out.push('-'),
            '\u{2192}' => out.push_str("->"),
            '\u{2190}' => out.push_str("<-"),
            '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}' => out.push('\''),
            c if (' '..='~').contains(&c) => out.push(c),
            _ => {}
        }
    }
    out
}

/// A label queued for stacked placement inside the plot or in the axis margin.
struct PendingLabel {
    rect: LabelRect,
    text: String,
    color: [u8; 3],
    chip: bool,
    bold: bool,
}

impl PendingLabel {
    fn chip(rect: LabelRect, text: String, color: [u8; 3]) -> Self {
        Self {
            rect,
            text,
            color,
            chip: true,
            bold: false,
        }
    }
}

/// Shift a rect so it lies fully inside `[x_lo, x_hi] x [y_lo, y_hi]`.
fn clamp_rect(rect: &mut LabelRect, x_lo: f64, x_hi: f64, y_lo: f64, y_hi: f64) {
    let max_x = (x_hi - rect.w).max(x_lo);
    rect.x = rect.x.clamp(x_lo, max_x);
    let max_y = (y_hi - rect.h).max(y_lo);
    rect.y = rect.y.clamp(y_lo, max_y);
}

/// Nice 1/2/5 tick step covering `range` in about `target` intervals.
fn nice_step(range: f64, target: f64) -> f64 {
    if range <= 0.0 || !range.is_finite() {
        return 1.0;
    }
    let raw = range / target.max(1.0);
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let nice = if norm < 1.5 {
        1.0
    } else if norm < 3.5 {
        2.0
    } else if norm < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// Hark price-tick step: 1/2/2.5/5/10 x power of ten nearest (log scale)
/// to `range / target` (matches matplotlib's labels, e.g. 0.0025 / 50).
fn nice_step_hark(range: f64, target: f64) -> f64 {
    if range <= 0.0 || !range.is_finite() {
        return 1.0;
    }
    let raw = range / target.max(1.0);
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let mut best = 10.0f64;
    let mut best_d = f64::INFINITY;
    for f in [1.0f64, 2.0, 2.5, 5.0, 10.0] {
        let d = (norm.ln() - f.ln()).abs();
        if d < best_d {
            best_d = d;
            best = f;
        }
    }
    if best >= 10.0 {
        mag * 10.0
    } else {
        best * mag
    }
}

#[allow(clippy::too_many_arguments)]
fn clip_segment(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    rx0: f64,
    ry0: f64,
    rx1: f64,
    ry1: f64,
) -> Option<(f64, f64, f64, f64)> {
    // Liang-Barsky clip of segment (x0,y0)-(x1,y1) to the rect.
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    let edges = [(-dx, x0 - rx0), (dx, rx1 - x0), (-dy, y0 - ry0), (dy, ry1 - y0)];
    for (p, q) in edges {
        if p.abs() < f64::EPSILON {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else if r < t0 {
                return None;
            } else if r < t1 {
                t1 = r;
            }
        }
    }
    if t1 < t0 {
        return None;
    }
    Some((
        x0 + dx * t0,
        y0 + dy * t0,
        x0 + dx * t1,
        y0 + dy * t1,
    ))
}

struct Layout {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    p_lo: f64,
    p_hi: f64,
    t_first: i64,
    t_last: i64,
    n: usize,
}

impl Layout {
    fn x_for_index(&self, idx: f64) -> f64 {
        if self.n <= 1 {
            return (self.x0 + self.x1) / 2.0;
        }
        self.x0 + (idx + 0.5) / self.n as f64 * (self.x1 - self.x0)
    }

    fn x_for_time(&self, time: i64) -> f64 {
        if self.n <= 1 {
            return (self.x0 + self.x1) / 2.0;
        }
        let spacing = ((self.t_last - self.t_first) as f64 / (self.n - 1) as f64).max(1.0);
        let idx = (time - self.t_first) as f64 / spacing;
        self.x_for_index(idx)
    }

    fn y_for_price(&self, price: f64) -> f64 {
        if (self.p_hi - self.p_lo).abs() < f64::EPSILON {
            return (self.y0 + self.y1) / 2.0;
        }
        self.y1 - (price - self.p_lo) / (self.p_hi - self.p_lo) * (self.y1 - self.y0)
    }
}

fn point_px(layout: &Layout, p: &ChartPoint) -> (f64, f64) {
    (layout.x_for_time(p.time), layout.y_for_price(p.price))
}

fn annotation_prices(annotations: &[Annotation]) -> Vec<f64> {
    let mut out = Vec::new();
    for a in annotations {
        match a {
            Annotation::Trendline { points, .. } => out.extend(points.iter().map(|p| p.price)),
            Annotation::Hline { price, .. } => out.push(*price),
            Annotation::Zone {
                from_price,
                to_price,
                ..
            } => {
                out.push(*from_price);
                out.push(*to_price);
            }
            Annotation::Marker { price, .. } => out.push(*price),
            Annotation::Trade {
                entry,
                stop_loss,
                take_profit,
                ..
            } => {
                out.push(*entry);
                out.push(*stop_loss);
                out.push(*take_profit);
            }
        }
    }
    out
}

pub fn draw(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> Result<Vec<u8>> {
    match spec.style {
        ChartStyle::Hark => draw_hark(spec, bars, detected, analysis),
        ChartStyle::Target => draw_target(spec, bars, detected, analysis),
        ChartStyle::Classic => draw_classic(spec, bars, detected),
    }
}

fn draw_classic(spec: &ChartSpec, bars: &[Bar], detected: &Detected) -> Result<Vec<u8>> {
    let width = spec.width.unwrap_or(crate::DEFAULT_WIDTH).clamp(400, 2400);
    let height = spec.height.unwrap_or(crate::DEFAULT_HEIGHT).clamp(300, 1600);
    let (fw, fh) = (width as i32, height as i32);
    let mut canvas = Canvas::new(fw * SS, fh * SS, BG);

    let axis_right = spec.price_axis_right;

    // Status line ("BOS down - trend down") sits on its own line under the
    // title, so the taller title block can never overlap the title text.
    let status_text: Option<String> = if spec.auto.enabled() {
        let mut bits: Vec<String> = Vec::new();
        if let Some(bos) = &detected.bos {
            bits.push(format!("BOS {}", bos.direction));
        }
        if let Some(trend) = &detected.trend {
            bits.push(format!("trend {}", trend.direction));
        }
        if bits.is_empty() {
            None
        } else {
            Some(bits.join(" - "))
        }
    } else {
        None
    };
    let title_h = if status_text.is_some() { 56.0 } else { 40.0 };
    let bottom = 28.0;
    let y0 = title_h + 4.0;
    let y1 = fh as f64 - bottom;

    // Price range incl. annotations (auto extremes are inside bars already).
    let mut p_lo = f64::INFINITY;
    let mut p_hi = f64::NEG_INFINITY;
    for b in bars {
        p_lo = p_lo.min(b.low);
        p_hi = p_hi.max(b.high);
    }
    for p in annotation_prices(&spec.annotations) {
        if p.is_finite() {
            p_lo = p_lo.min(p);
            p_hi = p_hi.max(p);
        }
    }
    let draw_auto_zone = spec.auto.enabled() && spec.auto_zone;
    if draw_auto_zone {
        if let Some(z) = &detected.auto_zone {
            p_lo = p_lo.min(z.from_price).min(z.to_price);
            p_hi = p_hi.max(z.from_price).max(z.to_price);
        }
    }
    if !p_lo.is_finite() || !p_hi.is_finite() {
        return Err(ChartError::Render("no finite prices".into()));
    }
    if (p_hi - p_lo).abs() < f64::EPSILON {
        p_lo -= 0.5;
        p_hi += 0.5;
    }
    let pad = (p_hi - p_lo) * 0.08;
    p_lo -= pad;
    p_hi += pad;

    // Price ticks (labels sized before the margin is computed).
    let step = nice_step(p_hi - p_lo, 6.0);
    let mut ticks: Vec<(f64, String)> = Vec::new();
    let mut tick = (p_lo / step).ceil() * step;
    while tick <= p_hi {
        ticks.push((tick, fmt_price(&spec.symbol, tick)));
        tick += step;
    }
    let tick_w = ticks
        .iter()
        .map(|(_, l)| Canvas::text_width_final(l, 1))
        .fold(0.0f64, f64::max);

    // Level-label texts (hline + trade): their chips live in the axis margin,
    // in a column separate from the price numbers, so the margin is sized
    // for the longest label + the longest price. Labels too wide for the
    // capped margin fall back to stacked chips inside the plot.
    let mut level_texts: Vec<String> = Vec::new();
    for annotation in &spec.annotations {
        match annotation {
            Annotation::Hline { price, label, .. } => {
                level_texts.push(
                    label
                        .clone()
                        .unwrap_or_else(|| fmt_price(&spec.symbol, *price)),
                );
            }
            Annotation::Trade {
                entry,
                stop_loss,
                take_profit,
                label,
                ..
            } => {
                let (e, s, t) =
                    crate::trade_label_texts(&spec.symbol, *entry, *stop_loss, *take_profit, label.as_deref());
                level_texts.push(e);
                level_texts.push(s);
                level_texts.push(t);
            }
            _ => {}
        }
    }
    let cap_margin = (fw as f64 * 0.45).max(140.0);
    let avail_chip_col = (cap_margin - tick_w - 22.0).max(0.0);
    let chip_col_w = level_texts
        .iter()
        .map(|t| chip_size(t, 1).0)
        .filter(|w| *w <= avail_chip_col)
        .fold(0.0f64, f64::max);
    let margin_axis = if chip_col_w > 0.0 {
        chip_col_w + tick_w + 22.0
    } else {
        tick_w + 14.0
    }
    .max(56.0);
    let (margin_left, margin_right) = if axis_right {
        (14.0, margin_axis)
    } else {
        (margin_axis, 14.0)
    };
    let x0 = margin_left;
    let x1 = fw as f64 - margin_right;

    let layout = Layout {
        x0,
        x1,
        y0,
        y1,
        p_lo,
        p_hi,
        t_first: bars.first().map(|b| b.time).unwrap_or(0),
        t_last: bars.last().map(|b| b.time).unwrap_or(1),
        n: bars.len(),
    };

    // Zone start: explicit fromTime wins; otherwise (auto on) the candle
    // that formed the latest swing inside the zone band; else full width.
    let zone_start_time = |from_time: Option<i64>, from_price: f64, to_price: f64| -> Option<i64> {
        if let Some(t) = from_time {
            Some(t)
        } else if spec.auto.enabled() {
            crate::matched_swing_time(&detected.swings, from_price, to_price)
        } else {
            None
        }
    };
    // Trade lines start at the trade time, or at the last ~25% of bars.
    let trade_x0 = |time: Option<i64>| -> f64 {
        let x = match time {
            Some(t) => layout.x_for_time(t),
            None => layout.x_for_index(bars.len().saturating_sub(1) as f64 * 0.75),
        };
        x.clamp(x0, x1)
    };

    // Plot background + border.
    canvas.fill(x0, y0, x1, y1, PLOT_BG);

    // Title top-left; status on its own line underneath it.
    let symbol = if spec.symbol.trim().is_empty() {
        "Chart"
    } else {
        spec.symbol.trim()
    };
    let title = match &spec.title {
        Some(t) if !t.trim().is_empty() => {
            let t = t.trim();
            if t.to_ascii_uppercase().contains(&symbol.to_ascii_uppercase()) {
                t.to_string()
            } else {
                format!("{t}  {symbol} {}", spec.timeframe)
            }
        }
        _ => format!("{symbol} {}", spec.timeframe),
    };
    canvas.text(12.0, 8.0, &title, 2, TEXT, true, Align::Left);
    if let Some(status) = &status_text {
        canvas.text(12.0, 40.0, status, 1, MUTED, false, Align::Left);
    }

    // ---- zone fills (under candles) + trade risk/TP shading ----
    for annotation in &spec.annotations {
        match annotation {
            Annotation::Zone {
                from_price,
                to_price,
                from_time,
                to_time,
                color,
                opacity,
                ..
            } => {
                let start = zone_start_time(*from_time, *from_price, *to_price);
                let zx0 = start.map(|t| layout.x_for_time(t)).unwrap_or(x0);
                let zx1 = to_time.map(|t| layout.x_for_time(t)).unwrap_or(x1);
                let (zx0, zx1) = (zx0.max(x0).min(x1), zx1.max(x0).min(x1));
                let (zy_top, zy_bot) = (
                    layout.y_for_price((*from_price).max(*to_price)),
                    layout.y_for_price((*from_price).min(*to_price)),
                );
                let c = col(color, [59, 130, 246]);
                if zx1 > zx0 && zy_bot > zy_top {
                    canvas.fill_alpha(zx0, zy_top, zx1, zy_bot, c, (*opacity).clamp(0.0, 1.0));
                }
            }
            Annotation::Trade {
                side,
                entry,
                stop_loss,
                take_profit,
                time,
                ..
            } => {
                let tx0 = trade_x0(*time);
                let ey = layout.y_for_price(*entry);
                let profit_up = (side == "buy" && *take_profit > *entry)
                    || (side == "sell" && *take_profit < *entry);
                let tp_c = if profit_up { UP } else { DOWN };
                let sl_c = if profit_up { DOWN } else { UP };
                let tsy = layout.y_for_price(*take_profit);
                let ssy = layout.y_for_price(*stop_loss);
                canvas.fill_alpha(tx0, ey.min(tsy), x1, ey.max(tsy), tp_c, 0.10);
                canvas.fill_alpha(tx0, ey.min(ssy), x1, ey.max(ssy), sl_c, 0.10);
            }
            _ => {}
        }
    }
    // Auto supply/demand zone fill.
    if draw_auto_zone {
        if let Some(z) = &detected.auto_zone {
            let c = if z.kind == "supply" {
                [239, 83, 80]
            } else {
                [38, 166, 154]
            };
            let zx0 = layout.x_for_time(z.time).clamp(x0, x1);
            let zy_top = layout.y_for_price(z.to_price.max(z.from_price));
            let zy_bot = layout.y_for_price(z.to_price.min(z.from_price));
            if zy_bot > zy_top && x1 > zx0 {
                canvas.fill_alpha(zx0, zy_top, x1, zy_bot, c, 0.18);
            }
        }
    }

    // ---- grid + price tick labels (own column in the margin) ----
    for (tick, label) in &ticks {
        let ty = layout.y_for_price(*tick);
        if ty > y0 && ty < y1 {
            canvas.line(x0, ty, x1, ty, GRID, 1.0, LineStyle::Solid);
            if axis_right {
                // Level chips occupy the column next to the plot; price
                // numbers sit in their own column beyond them.
                let tx = if chip_col_w > 0.0 {
                    x1 + 4.0 + chip_col_w + 6.0
                } else {
                    x1 + 6.0
                };
                canvas.text(tx, ty - 7.0, label, 1, MUTED, false, Align::Left);
            } else {
                canvas.text(x0 - 6.0, ty - 7.0, label, 1, MUTED, false, Align::Right);
            }
        }
    }
    // time ticks (~6)
    let n_ticks = 6usize;
    for k in 0..n_ticks {
        let idx = if n_ticks == 1 {
            0.0
        } else {
            k as f64 * (bars.len().saturating_sub(1) as f64) / (n_ticks - 1) as f64
        };
        let tx = layout.x_for_index(idx);
        if tx > x0 && tx < x1 {
            canvas.line(tx, y0, tx, y1, GRID, 1.0, LineStyle::Solid);
        }
        let bar_idx = idx.round() as usize;
        if let Some(bar) = bars.get(bar_idx) {
            let label = format_utc_time(bar.time, layout.t_last - layout.t_first);
            canvas.text(tx, y1 + 6.0, &label, 1, MUTED, false, Align::Center);
        }
    }

    // ---- candles ----
    let slot = if bars.is_empty() {
        1.0
    } else {
        (x1 - x0) / bars.len() as f64
    };
    let body_half = (slot * 0.32).clamp(0.6, 9.0);
    for (i, bar) in bars.iter().enumerate() {
        let cx = layout.x_for_index(i as f64);
        let color = if bar.close >= bar.open { UP } else { DOWN };
        canvas.line(
            cx,
            layout.y_for_price(bar.high),
            cx,
            layout.y_for_price(bar.low),
            color,
            1.0,
            LineStyle::Solid,
        );
        let oy = layout.y_for_price(bar.open);
        let cy = layout.y_for_price(bar.close);
        let (top, bot) = (oy.min(cy), (oy.max(cy) - oy.min(cy)).max(1.2) + oy.min(cy));
        canvas.fill(cx - body_half, top, cx + body_half, bot, color);
    }

    // ---- plot border ----
    canvas.line(x0, y0, x1, y0, BORDER, 1.0, LineStyle::Solid);
    canvas.line(x0, y1, x1, y1, BORDER, 1.0, LineStyle::Solid);
    canvas.line(x0, y0, x0, y1, BORDER, 1.0, LineStyle::Solid);
    canvas.line(x1, y0, x1, y1, BORDER, 1.0, LineStyle::Solid);

    // ---- annotation lines; labels queued for stacked placement ----
    let mut margin_labels: Vec<PendingLabel> = Vec::new();
    let mut inside_labels: Vec<PendingLabel> = Vec::new();
    // Level labels (hline/trade): margin chips when they fit the reserved
    // column, else stacked chips inside the plot. Either way the rect never
    // crosses into the price-number column or off-canvas.
    let push_level = |text: String,
                      color: [u8; 3],
                      price: f64,
                      margin_labels: &mut Vec<PendingLabel>,
                      inside_labels: &mut Vec<PendingLabel>| {
        let (w, h) = chip_size(&text, 1);
        let cy = layout.y_for_price(price);
        if w <= avail_chip_col && avail_chip_col > 0.0 {
            let lx = if axis_right {
                x1 + 4.0
            } else {
                // Right edge of the chip column (beyond the tick column).
                x0 - 6.0 - tick_w - 6.0 - w
            };
            margin_labels.push(PendingLabel::chip(
                LabelRect {
                    x: lx,
                    y: cy - h / 2.0,
                    w,
                    h,
                },
                text,
                color,
            ));
        } else {
            let lx = if axis_right { x1 - w - 4.0 } else { x0 + 4.0 };
            let mut rect = LabelRect {
                x: lx,
                y: cy - h / 2.0,
                w,
                h,
            };
            clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
            inside_labels.push(PendingLabel::chip(rect, text, color));
        }
    };

    for annotation in &spec.annotations {
        match annotation {
            Annotation::Trendline {
                points,
                extend,
                color,
                label,
            } => {
                let c = col(color, [167, 139, 250]);
                let (ax, ay) = point_px(&layout, &points[0]);
                let (mut bx, mut by) = point_px(&layout, &points[1]);
                if *extend && bx > ax {
                    // extend ray to the right plot edge
                    let slope = (by - ay) / (bx - ax);
                    by = ay + slope * (x1 - ax);
                    bx = x1;
                }
                if let Some((sx0, sy0, sx1, sy1)) = clip_segment(ax, ay, bx, by, x0, y0, x1, y1) {
                    canvas.line(sx0, sy0, sx1, sy1, c, 1.6, LineStyle::Solid);
                    for (px, py) in [(sx0, sy0), (sx1, sy1)] {
                        canvas.disc(px, py, 2.2, c);
                    }
                    if let Some(text) = label {
                        let (w, h) = chip_size(text, 1);
                        let mut rect = LabelRect {
                            x: sx1 - w,
                            y: sy1 - h - 4.0,
                            w,
                            h,
                        };
                        clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                        inside_labels
                            .push(PendingLabel::chip(rect, text.clone(), c));
                    }
                }
            }
            Annotation::Hline {
                price,
                label,
                color,
                style,
            } => {
                let c = col(color, [251, 191, 36]);
                let hy = layout.y_for_price(*price);
                if hy >= y0 && hy <= y1 {
                    canvas.line(x0, hy, x1, hy, c, 1.2, *style);
                }
                let text = label
                    .clone()
                    .unwrap_or_else(|| fmt_price(&spec.symbol, *price));
                push_level(text, c, *price, &mut margin_labels, &mut inside_labels);
            }
            Annotation::Zone {
                from_price,
                to_price,
                from_time,
                to_time,
                label,
                color,
                ..
            } => {
                let c = col(color, [59, 130, 246]);
                let start = zone_start_time(*from_time, *from_price, *to_price);
                let zx0 = start.map(|t| layout.x_for_time(t)).unwrap_or(x0);
                let zx1 = to_time.map(|t| layout.x_for_time(t)).unwrap_or(x1);
                let (zx0, zx1) = (zx0.max(x0).min(x1), zx1.max(x0).min(x1));
                for price in [*from_price, *to_price] {
                    let zy = layout.y_for_price(price);
                    if zy >= y0 && zy <= y1 && zx1 > zx0 {
                        canvas.line(zx0, zy, zx1, zy, c, 1.2, LineStyle::Solid);
                    }
                }
                if let Some(text) = label {
                    let zy_top = layout.y_for_price((*from_price).max(*to_price));
                    let (w, h) = chip_size(text, 1);
                    let mut rect = LabelRect {
                        x: zx0 + 6.0,
                        y: zy_top + 4.0,
                        w,
                        h,
                    };
                    clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                    inside_labels.push(PendingLabel::chip(rect, text.clone(), c));
                }
            }
            Annotation::Marker {
                time,
                price,
                text,
                color,
            } => {
                let c = col(color, [250, 204, 21]);
                let mx = layout.x_for_time(*time).clamp(x0, x1);
                let my = layout.y_for_price(*price).clamp(y0, y1);
                // diamond
                canvas.line(mx, my - 4.0, mx + 4.0, my, c, 1.6, LineStyle::Solid);
                canvas.line(mx + 4.0, my, mx, my + 4.0, c, 1.6, LineStyle::Solid);
                canvas.line(mx, my + 4.0, mx - 4.0, my, c, 1.6, LineStyle::Solid);
                canvas.line(mx - 4.0, my, mx, my - 4.0, c, 1.6, LineStyle::Solid);
                let (w, h) = chip_size(text, 1);
                let ly = if my - h - 6.0 >= y0 {
                    my - h - 6.0
                } else {
                    my + 6.0
                };
                let mut rect = LabelRect {
                    x: mx - w / 2.0,
                    y: ly,
                    w,
                    h,
                };
                clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                inside_labels.push(PendingLabel::chip(rect, text.clone(), c));
            }
            Annotation::Trade {
                entry,
                stop_loss,
                take_profit,
                time,
                label,
                ..
            } => {
                let tx0 = trade_x0(*time);
                let entry_c = [96, 165, 250];
                let ey = layout.y_for_price(*entry);
                let sy = layout.y_for_price(*stop_loss);
                let ty = layout.y_for_price(*take_profit);
                canvas.line(tx0, ey, x1, ey, entry_c, 1.4, LineStyle::Solid);
                canvas.line(tx0, sy, x1, sy, DOWN, 1.4, LineStyle::Dashed);
                canvas.line(tx0, ty, x1, ty, UP, 1.4, LineStyle::Dashed);
                let (entry_t, sl_t, tp_t) = crate::trade_label_texts(
                    &spec.symbol,
                    *entry,
                    *stop_loss,
                    *take_profit,
                    label.as_deref(),
                );
                push_level(entry_t, entry_c, *entry, &mut margin_labels, &mut inside_labels);
                push_level(sl_t, DOWN, *stop_loss, &mut margin_labels, &mut inside_labels);
                push_level(tp_t, UP, *take_profit, &mut margin_labels, &mut inside_labels);
            }
        }
    }

    // ---- auto overlays ----
    if spec.auto.enabled() {
        // Auto zone edges + label (fill already drawn under the candles).
        if draw_auto_zone {
            if let Some(z) = &detected.auto_zone {
                let c = if z.kind == "supply" {
                    [239, 83, 80]
                } else {
                    [38, 166, 154]
                };
                let zx0 = layout.x_for_time(z.time).clamp(x0, x1);
                for price in [z.from_price, z.to_price] {
                    let zy = layout.y_for_price(price);
                    if zy >= y0 && zy <= y1 {
                        canvas.line(zx0, zy, x1, zy, c, 1.2, LineStyle::Solid);
                    }
                }
                let zy_top = layout.y_for_price(z.to_price.max(z.from_price));
                let text = z.label().to_string();
                let (w, h) = chip_size(&text, 1);
                let mut rect = LabelRect {
                    x: zx0 + 6.0,
                    y: zy_top + 4.0,
                    w,
                    h,
                };
                clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                inside_labels.push(PendingLabel::chip(rect, text, c));
            }
        }
        // BOS: dashed segment from the broken swing to the break candle
        // only (never full width), labelled "BOS" at the break.
        if let Some(bos) = &detected.bos {
            let c = [251, 146, 60];
            let bx0 = layout.x_for_time(bos.swing_time).clamp(x0, x1);
            let bx1 = layout.x_for_time(bos.time).clamp(x0, x1);
            let by = layout.y_for_price(bos.swing_price);
            if by >= y0 && by <= y1 && bx1 > bx0 {
                canvas.line(bx0, by, bx1, by, c, 1.5, LineStyle::Dashed);
                let (w, h) = chip_size("BOS", 1);
                let ly = if bos.direction == "down" {
                    by + 6.0
                } else {
                    by - h - 6.0
                };
                let mut rect = LabelRect {
                    x: bx1 + 4.0,
                    y: ly,
                    w,
                    h,
                };
                clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                inside_labels.push(PendingLabel::chip(rect, "BOS".to_string(), c));
            }
        }
        // Trendline through the detected points, extended only a few bars
        // past the last point and labelled at its end inside the plot.
        if let Some(trend) = &detected.trend {
            if trend.points.len() >= 2 {
                let c = [167, 139, 250];
                let first = &trend.points[0];
                let last = &trend.points[trend.points.len() - 1];
                let (ax, ay) = point_px(&layout, first);
                let (bx, by) = point_px(&layout, last);
                let last_idx = bars
                    .iter()
                    .position(|b| b.time == last.time)
                    .map(|i| i as f64)
                    .unwrap_or((bars.len().saturating_sub(1)) as f64);
                let ex = layout.x_for_index(last_idx + 4.0).min(x1);
                let (ex, ey) = if bx > ax && (bx - ax).abs() > f64::EPSILON {
                    let slope = (by - ay) / (bx - ax);
                    (ex, ay + slope * (ex - ax))
                } else {
                    (bx, by)
                };
                if let Some((sx0, sy0, sx1, sy1)) = clip_segment(ax, ay, ex, ey, x0, y0, x1, y1) {
                    canvas.line(sx0, sy0, sx1, sy1, c, 1.6, LineStyle::Solid);
                    for point in &trend.points {
                        let (px, py) = point_px(&layout, point);
                        canvas.disc(px.clamp(x0, x1), py.clamp(y0, y1), 2.2, c);
                    }
                    let (w, h) = chip_size("Trend", 1);
                    let mut rect = LabelRect {
                        x: sx1 - w,
                        y: sy1 - h - 4.0,
                        w,
                        h,
                    };
                    clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
                    inside_labels.push(PendingLabel::chip(rect, "Trend".to_string(), c));
                }
            }
        }
        // Swing tags: key swings by default (last 3 trend swings + broken).
        let high_c = [251, 191, 36];
        let low_c = [56, 189, 248];
        for swing in &crate::labelled_swings(detected, spec.swing_labels) {
            let sx = layout.x_for_time(swing.time).clamp(x0, x1);
            let sy = layout.y_for_price(swing.price).clamp(y0, y1);
            let c = if swing.kind == "high" { high_c } else { low_c };
            canvas.disc(sx, sy, 2.4, c);
            let tw = Canvas::text_width_final(&swing.label, 1);
            let (ly, rect) = if swing.kind == "high" {
                canvas.line(sx - 3.5, sy - 4.0, sx, sy - 8.0, c, 1.4, LineStyle::Solid);
                canvas.line(sx, sy - 8.0, sx + 3.5, sy - 4.0, c, 1.4, LineStyle::Solid);
                (
                    sy - 24.0,
                    LabelRect {
                        x: sx - tw / 2.0,
                        y: sy - 24.0,
                        w: tw,
                        h: 14.0,
                    },
                )
            } else {
                canvas.line(sx - 3.5, sy + 4.0, sx, sy + 8.0, c, 1.4, LineStyle::Solid);
                canvas.line(sx, sy + 8.0, sx + 3.5, sy + 4.0, c, 1.4, LineStyle::Solid);
                (
                    sy + 10.0,
                    LabelRect {
                        x: sx - tw / 2.0,
                        y: sy + 10.0,
                        w: tw,
                        h: 14.0,
                    },
                )
            };
            let _ = ly;
            let mut rect = rect;
            clamp_rect(&mut rect, x0 + 2.0, x1 - 2.0, y0 + 2.0, y1 - 2.0);
            inside_labels.push(PendingLabel {
                rect,
                text: swing.label.clone(),
                color: c,
                chip: false,
                bold: true,
            });
        }
    }

    // ---- draw stacked labels (margin column, then inside-plot labels) ----
    if !margin_labels.is_empty() {
        let mut rects: Vec<LabelRect> = margin_labels.iter().map(|l| l.rect).collect();
        stack_label_rects(&mut rects, y0 + 2.0, y1 - 2.0, 2.0);
        for (label, rect) in margin_labels.iter().zip(rects.iter()) {
            canvas.chip_at(rect, &label.text, 1, label.color);
        }
    }
    if !inside_labels.is_empty() {
        let mut rects: Vec<LabelRect> = inside_labels.iter().map(|l| l.rect).collect();
        stack_label_rects(&mut rects, y0 + 2.0, y1 - 2.0, 2.0);
        for (label, rect) in inside_labels.iter().zip(rects.iter()) {
            if label.chip {
                canvas.chip_at(rect, &label.text, 1, label.color);
            } else {
                // Plain swing tags get a small dark backing so a trendline
                // or level crossing the tag stays readable.
                canvas.fill(
                    (rect.x - 2.0).max(x0),
                    (rect.y - 1.0).max(y0),
                    (rect.x1() + 2.0).min(x1),
                    (rect.y1() + 1.0).min(y1),
                    CHIP_BG,
                );
                canvas.text(
                    rect.x,
                    rect.y,
                    &label.text,
                    1,
                    label.color,
                    label.bold,
                    Align::Left,
                );
            }
        }
    }

    let rows = canvas.to_rgb_rows();
    encode_png(&rows, width, height)
}

/// One hark label after placement (colour/bold/chip for the drawer).
pub(crate) struct PlannedLabel {
    pub text: String,
    pub rect: LabelRect,
    pub color: [u8; 3],
    pub kind: &'static str,
    pub bold: bool,
    pub chip: bool,
    pub size: f64,
}

/// Hark geometry + label plan shared by `draw_hark` and
/// `jfx_chart::hark_label_layout`, so asserted rects are the drawn rects.
pub(crate) struct HarkPlan {
    pub width: u32,
    pub height: u32,
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
    pub domain: f64,
    pub p_lo: f64,
    pub p_hi: f64,
    pub axis_label_rect: LabelRect,
    pub plot_rect: LabelRect,
    pub labels: Vec<PlannedLabel>,
    /// Legend panel under the plot (explained methods with `"legend": true`
    /// only; `None` by default so the plot owns the full image height).
    pub legend_rect: Option<LabelRect>,
    /// Legend lines (header first, then one per analysed object); empty
    /// unless `spec.legend` is on.
    pub legend_lines: Vec<String>,
}

/// Minimum gap (final px) between a trade chip's right edge and the first
/// price-axis number.
const HARK_CHIP_AXIS_GAP: f64 = 8.0;

/// Anchor point (final px) for an analysed object's numbered badge.
#[allow(clippy::too_many_arguments)]
fn badge_anchor(
    o: &crate::AnalysedObject,
    index_of_time: &dyn Fn(i64) -> Option<f64>,
    index_for_time: &dyn Fn(i64) -> f64,
    x_for_index: &dyn Fn(f64) -> f64,
    y_for_price: &dyn Fn(f64) -> f64,
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    nf: f64,
) -> (f64, f64) {
    if o.kind == "trade" {
        let price = o.prices.first().copied().unwrap_or(0.0);
        return (
            x_for_index(nf + 8.0).clamp(x0, x1),
            y_for_price(price).clamp(y0, y1),
        );
    }
    let mid = |v: &[f64]| -> Option<f64> {
        match v.len() {
            0 => None,
            1 => Some(v[0]),
            _ => Some((v[0] + v[1]) / 2.0),
        }
    };
    let (time, price) = match o.kind.as_str() {
        // Midpoint of the line (the endpoints already carry swing badges).
        "trendline" => (
            match (o.bar_times.first(), o.bar_times.last()) {
                (Some(a), Some(b)) => Some((*a + *b) / 2),
                _ => o.bar_times.first().copied(),
            },
            match (o.prices.first(), o.prices.last()) {
                (Some(a), Some(b)) => Some((a + b) / 2.0),
                _ => o.prices.first().copied(),
            },
        ),
        "bos" | "choch" => (
            o.bar_times.get(1).or_else(|| o.bar_times.first()).copied(),
            o.prices.first().copied(),
        ),
        "order_block" | "fvg" | "supply_zone" | "demand_zone" => {
            (o.bar_times.first().copied(), mid(&o.prices))
        }
        "resistance" | "support" | "liquidity" => {
            (o.bar_times.last().copied(), o.prices.first().copied())
        }
        _ => (o.bar_times.first().copied(), o.prices.first().copied()),
    };
    let (Some(t), Some(pr)) = (time, price) else {
        return ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    };
    let idx = index_of_time(t).unwrap_or_else(|| index_for_time(t));
    (
        x_for_index(idx).clamp(x0, x1),
        y_for_price(pr).clamp(y0, y1),
    )
}

/// Collision-resolved badge rect next to its anchor (disc sized to the
/// number text plus padding).
fn resolve_badge(
    anchor: (f64, f64),
    text_w: f64,
    obstacles: &[LabelRect],
    bounds: LabelRect,
) -> LabelRect {
    let desired = LabelRect {
        x: anchor.0 + 6.0,
        y: anchor.1 - 8.0,
        w: text_w + 10.0,
        h: 16.0,
    };
    crate::resolve_label_rect(&desired, anchor, obstacles, bounds, 2.0)
}

/// Compute hark geometry and every label rectangle (collision-resolved).
///
/// The price axis is pushed right of the chips: tick numbers start at
/// `x1 + 10`, chips must end by `x1 - 2` (fully inside the plot, gap
/// `>= HARK_CHIP_AXIS_GAP` before the numbers), and when the longest
/// trade chip would not fit in the script's 16-bar right extension the
/// x domain is widened so the chip column starting at `e + 0.5` still
/// fits. Trade/hline chips stack vertically among themselves; the
/// in-plot labels (swing tags, Supply/Demand, BOS, manual trend/marker
/// labels) are then placed with `resolve_label_rect` against the chips
/// and each other.
pub(crate) fn plan_hark(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> Result<HarkPlan> {
    let width = spec.width.unwrap_or(1320).clamp(400, 2400);
    let height = spec.height.unwrap_or(770).clamp(300, 1600);
    let (fw, fh) = (width as i32, height as i32);
    let n = bars.len();
    if n == 0 {
        return Err(ChartError::Render("no finite prices".into()));
    }
    let nf = n as f64;
    let e_trade = nf + 8.0;

    let mut p_lo = f64::INFINITY;
    let mut p_hi = f64::NEG_INFINITY;
    for b in bars {
        p_lo = p_lo.min(b.low);
        p_hi = p_hi.max(b.high);
    }
    for a in &spec.annotations {
        if let Annotation::Trade {
            entry,
            stop_loss,
            take_profit,
            ..
        } = a
        {
            p_lo = p_lo.min(*entry).min(*stop_loss).min(*take_profit);
            p_hi = p_hi.max(*entry).max(*stop_loss).max(*take_profit);
        }
    }
    if !p_lo.is_finite() || !p_hi.is_finite() {
        return Err(ChartError::Render("no finite prices".into()));
    }
    if (p_hi - p_lo).abs() < f64::EPSILON {
        p_lo -= 0.5;
        p_hi += 0.5;
    }
    let pad = (p_hi - p_lo) * 0.05;
    p_lo -= pad;
    p_hi += pad;

    let step = nice_step_hark(p_hi - p_lo, 6.0);
    let mut tick_w = 0.0f64;
    let mut tick = (p_lo / step).ceil() * step;
    while tick <= p_hi + step * 1e-9 {
        tick_w = tick_w.max(Canvas::text_width_final(&fmt_price(&spec.symbol, tick), 1));
        tick += step;
    }

    let x0 = 12.0;
    // Tick numbers: 10 px gap after the plot edge, 6 px canvas margin.
    let margin_right = tick_w + 16.0;
    let x1 = fw as f64 - margin_right;
    let y0 = 58.0;
    // The reasons legend (numbered badges + panel under the plot) is opt-in
    // via `"legend": true` (default off): with it on, an explained method
    // reserves a panel below the date labels (header + one line per numbered
    // object) and the plot shrinks to fit. Off, `legend_h` is 0 and the plot
    // uses the full image height, exactly as the legacy (non-explained)
    // layout does.
    let show_legend = spec.legend && analysis.is_some();
    let (legend_lines, legend_h): (Vec<String>, f64) = match analysis.filter(|_| show_legend) {
        Some(a) => {
            let mut lines = vec![format!(
                "{} bias {} - {}",
                a.method.as_str(),
                a.bias,
                if a.bias_reason.chars().count() > 100 {
                    format!("{}...", a.bias_reason.chars().take(97).collect::<String>())
                } else {
                    a.bias_reason.clone()
                }
            )];
            for o in &a.objects {
                lines.push(format!("{}. {}", o.id, o.short_reason));
            }
            let h = lines.len() as f64 * 15.0 + 10.0;
            (lines, h.min(240.0))
        }
        None => (Vec::new(), 0.0),
    };
    let y1 = if show_legend {
        fh as f64 - 32.0 - legend_h - 4.0
    } else {
        fh as f64 - 32.0
    };
    let legend_rect = if show_legend {
        Some(LabelRect {
            x: x0,
            y: y1 + 28.0,
            w: x1 - x0,
            h: legend_h,
        })
    } else {
        None
    };
    let axis_label_x = x1 + 10.0;
    let axis_label_rect = LabelRect {
        x: axis_label_x,
        y: y0,
        w: tick_w,
        h: y1 - y0,
    };
    let plot_rect = LabelRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    };
    // Chips end inside the plot; the gap to the axis numbers is then
    // (x1 + 10) - (x1 - 2) = 12 px >= HARK_CHIP_AXIS_GAP.
    let chip_right_max = (x1 - 2.0).max(x0 + 2.0);

    // Trade chip texts/widths first: they size the right extension.
    let mut trade_chips: Vec<(String, [u8; 3], f64)> = Vec::new();
    for a in &spec.annotations {
        if let Annotation::Trade {
            entry,
            stop_loss,
            take_profit,
            label,
            ..
        } = a
        {
            let (entry_t, sl_t, tp_t) = crate::trade_label_texts_hark(
                &spec.symbol,
                *entry,
                *stop_loss,
                *take_profit,
                label.as_deref(),
            );
            let y_for = |price: f64| y1 - (price - p_lo) / (p_hi - p_lo) * (y1 - y0);
            trade_chips.push((entry_t, HARK_ENTRY, y_for(*entry)));
            trade_chips.push((sl_t, DOWN, y_for(*stop_loss)));
            trade_chips.push((tp_t, UP, y_for(*take_profit)));
        }
    }
    let max_chip_w = trade_chips
        .iter()
        .map(|(t, _, _)| chip_size(t, 1).0)
        .fold(0.0f64, f64::max);
    let mut domain = nf + 25.0; // xlim -1 .. e+16 => width n+25
    if max_chip_w > 0.0 {
        let denom = chip_right_max - max_chip_w - x0;
        if denom > 20.0 {
            let needed = ((e_trade + 1.5) * (x1 - x0) / denom).ceil();
            domain = domain.max(needed);
        }
    }

    let x_for_index = |idx: f64| x0 + (idx + 1.0) / domain * (x1 - x0);
    let y_for_price = |price: f64| y1 - (price - p_lo) / (p_hi - p_lo) * (y1 - y0);
    let t_first = bars.first().map(|b| b.time).unwrap_or(0);
    let t_last = bars.last().map(|b| b.time).unwrap_or(1);
    let spacing = if n > 1 {
        ((t_last - t_first) as f64 / (n - 1) as f64).max(1.0)
    } else {
        1.0
    };
    let index_for_time = |time: i64| -> f64 { (time - t_first) as f64 / spacing };
    let index_of_time = |time: i64| -> Option<f64> {
        bars.iter()
            .position(|b| b.time == time)
            .map(|i| i as f64)
    };

    // Chips: trade chips share the column at e+0.5 (right-aligned to the
    // limit only on a canvas too narrow for the widened domain); hline
    // chips right-align to the same right edge. Stacked vertically so
    // chips never overlap each other.
    let mut chip_x = x_for_index(e_trade + 0.5);
    if max_chip_w > 0.0 && chip_x + max_chip_w > chip_right_max {
        chip_x = (chip_right_max - max_chip_w).max(x0 + 2.0);
    }
    let mut labels: Vec<PlannedLabel> = Vec::new();
    for (text, color, cy) in &trade_chips {
        let (w, h) = chip_size(text, 1);
        labels.push(PlannedLabel {
            text: text.clone(),
            rect: LabelRect {
                x: chip_x,
                y: (cy - h / 2.0).clamp(y0 + 1.0, (y1 - h).max(y0 + 1.0)),
                w,
                h,
            },
            color: *color,
            kind: "trade_chip",
            bold: false,
            chip: true,
            size: 0.0,
        });
    }
    for a in &spec.annotations {
        if let Annotation::Hline { price, label, .. } = a {
            let text = label
                .clone()
                .unwrap_or_else(|| fmt_price(&spec.symbol, *price));
            let (w, h) = chip_size(&text, 1);
            labels.push(PlannedLabel {
                rect: LabelRect {
                    x: (chip_right_max - w).max(x0 + 2.0),
                    y: (y_for_price(*price) - h / 2.0)
                        .clamp(y0 + 1.0, (y1 - h).max(y0 + 1.0)),
                    w,
                    h,
                },
                text,
                color: HARK_BOS,
                kind: "hline_chip",
                bold: false,
                chip: true,
                size: 0.0,
            });
        }
    }
    if labels.len() > 1 {
        let mut rects: Vec<LabelRect> = labels.iter().map(|l| l.rect).collect();
        stack_label_rects(&mut rects, y0 + 2.0, y1 - 2.0, 2.0);
        for (l, r) in labels.iter_mut().zip(rects.iter()) {
            l.rect = *r;
        }
    }
    // Defensive: no chip may cross `chip_right_max` (keeps the >= 8 px
    // gap to the axis numbers even after stacking/clamping fallout).
    debug_assert!(chip_right_max + 2.0 - HARK_CHIP_AXIS_GAP <= axis_label_x);
    for l in &mut labels {
        if l.rect.x1() > chip_right_max {
            l.rect.x = (chip_right_max - l.rect.w).max(x0 + 2.0);
        }
    }

    // Movable in-plot labels, in placement order: swing tags (tightly
    // anchored to their swing), Supply/Demand, BOS, manual trend labels,
    // markers. Each is resolved against the chips and already-placed
    // labels, inside the plot inset by 2 px.
    let text_h = GLYPH_H as f64 * 1.0 / SS as f64;
    struct Movable {
        text: String,
        desired: LabelRect,
        anchor: (f64, f64),
        color: [u8; 3],
        kind: &'static str,
        bold: bool,
    }
    let mut movable: Vec<Movable> = Vec::new();
    let tag_seq: &[crate::Swing] = if detected.trend.as_ref().is_some_and(|t| t.direction == "up") {
        &detected.higher_lows
    } else if !detected.lower_highs.is_empty() {
        &detected.lower_highs
    } else {
        &detected.higher_lows
    };
    for swing in tag_seq.iter().filter(|_| analysis.is_none()) {
        if let Some(idx) = index_of_time(swing.time) {
            let cx = x_for_index(idx);
            let cy = y_for_price(swing.price);
            let tw = Canvas::text_width_final(&swing.label, 1);
            let desired = if swing.kind == "high" {
                LabelRect { x: cx - tw / 2.0, y: cy - 20.0, w: tw, h: text_h }
            } else {
                LabelRect { x: cx - tw / 2.0, y: cy + 6.0, w: tw, h: text_h }
            };
            movable.push(Movable {
                text: swing.label.clone(),
                desired,
                anchor: (cx, cy),
                color: HARK_LH,
                kind: "swing",
                bold: true,
            });
        }
    }
    if spec.auto_zone && analysis.is_none() {
        if let Some(z) = &detected.zone {
            if let Some(idx) = index_of_time(z.time) {
                let down = z.kind == "supply";
                let c = if down { DOWN } else { UP };
                let label = if down { "Supply" } else { "Demand" };
                let lx = x_for_index(idx + 3.0);
                let tw = Canvas::text_width_final(label, 1);
                let (desired, anchor) = if down {
                    let zy_top = y_for_price(z.to_price.max(z.from_price));
                    (
                        LabelRect { x: lx, y: zy_top - 16.0, w: tw, h: text_h },
                        (lx, zy_top),
                    )
                } else {
                    let zy_bot = y_for_price(z.to_price.min(z.from_price));
                    (
                        LabelRect { x: lx, y: zy_bot + 2.0, w: tw, h: text_h },
                        (lx, zy_bot),
                    )
                };
                movable.push(Movable {
                    text: label.to_string(),
                    desired,
                    anchor,
                    color: c,
                    kind: if down { "supply" } else { "demand" },
                    bold: false,
                });
            }
        }
    }
    if let Some(bos) = detected.bos.as_ref().filter(|_| analysis.is_none()) {
        if let (Some(j), Some(k)) = (index_of_time(bos.swing_time), index_of_time(bos.time)) {
            let by = y_for_price(bos.swing_price);
            if by >= y0 && by <= y1 {
                let text = format!("BOS {}", fmt_price(&spec.symbol, bos.swing_price));
                let tw = Canvas::text_width_final(&text, 1);
                movable.push(Movable {
                    desired: LabelRect {
                        x: x_for_index(k + 3.5),
                        y: by - 7.0,
                        w: tw,
                        h: text_h,
                    },
                    anchor: (x_for_index(k + 3.0), by),
                    text,
                    color: HARK_BOS,
                    kind: "bos",
                    bold: false,
                });
                let _ = j;
            }
        }
    }
    for a in &spec.annotations {
        match a {
            Annotation::Trendline {
                points,
                label: Some(text),
                ..
            } => {
                let bx = x_for_index(index_for_time(points[1].time));
                let by = y_for_price(points[1].price);
                let (w, h) = chip_size(text, 1);
                movable.push(Movable {
                    desired: LabelRect { x: bx - w, y: by - h - 4.0, w, h },
                    anchor: (bx, by),
                    text: text.clone(),
                    color: HARK_LAVENDER,
                    kind: "trend",
                    bold: false,
                });
            }
            Annotation::Marker { time, price, text, color } => {
                let mx = x_for_index(index_for_time(*time)).clamp(x0, x1);
                let my = y_for_price(*price).clamp(y0, y1);
                let tw = Canvas::text_width_final(text, 1);
                movable.push(Movable {
                    desired: LabelRect {
                        x: mx - tw / 2.0,
                        y: (my - 20.0).max(y0 + 2.0),
                        w: tw,
                        h: text_h,
                    },
                    anchor: (mx, my),
                    text: text.clone(),
                    color: col(color, HARK_LH),
                    kind: "marker",
                    bold: true,
                });
            }
            _ => {}
        }
    }

    let bounds = LabelRect {
        x: x0 + 2.0,
        y: y0 + 2.0,
        w: (x1 - x0 - 4.0).max(0.0),
        h: (y1 - y0 - 4.0).max(0.0),
    };
    let mut obstacles: Vec<LabelRect> = labels.iter().map(|l| l.rect).collect();
    for m in movable {
        let rect = crate::resolve_label_rect(&m.desired, m.anchor, &obstacles, bounds, 2.0);
        obstacles.push(rect);
        labels.push(PlannedLabel {
            text: m.text,
            rect,
            color: m.color,
            kind: m.kind,
            bold: m.bold,
            chip: false,
            size: 0.0,
        });
    }

    // Explained methods with `"legend": true`: one numbered badge per
    // analysed object, resolved against the chips and every label placed so
    // far (never overlapping). Off by default — the numbers would mean
    // nothing without the legend panel, and the full reasons stay in JSON.
    if show_legend {
        if let Some(a) = analysis {
            for o in &a.objects {
                let anchor = badge_anchor(
                    o,
                    &index_of_time,
                    &index_for_time,
                    &x_for_index,
                    &y_for_price,
                    x0,
                    x1,
                    y0,
                    y1,
                    nf,
                );
                let text = o.id.to_string();
                let tw = Canvas::text_width_final(&text, 1);
                let rect = resolve_badge(anchor, tw, &obstacles, bounds);
                obstacles.push(rect);
                labels.push(PlannedLabel {
                    text,
                    rect,
                    color: HARK_LH,
                    kind: "explain_badge",
                    bold: true,
                    chip: false,
                    size: 0.0,
                });
            }
        }
    }

    Ok(HarkPlan {
        width,
        height,
        x0,
        x1,
        y0,
        y1,
        domain,
        p_lo,
        p_hi,
        axis_label_rect,
        plot_rect,
        labels,
        legend_rect,
        legend_lines,
    })
}

/// Hark-style renderer: a faithful port of `hark_chart.py` (matplotlib)
/// layout. `bars` is already the shown slice (last 110, see
/// `render_with_detected`); the x domain runs `-1 .. e+16` where
/// `e = n + 8` (widened when a mono-font trade chip needs more room, see
/// `plan_hark`), so trade chips sit inside the plot, clear of the
/// price-axis numbers, and in-plot labels are collision-resolved.
fn draw_hark(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> Result<Vec<u8>> {
    let plan = plan_hark(spec, bars, detected, analysis)?;
    let (width, height) = (plan.width, plan.height);
    let (fw, _fh) = (width as i32, height as i32);
    let mut canvas = Canvas::new(fw * SS, height as i32 * SS, HARK_BG);
    let n = bars.len();
    let nf = n as f64;
    let e_trade = nf + 8.0; // trade lines end (script: e = n + 8)
    let domain = plan.domain;
    let (p_lo, p_hi) = (plan.p_lo, plan.p_hi);
    let (x0, x1, y0, y1) = (plan.x0, plan.x1, plan.y0, plan.y1);

    // Price ticks (matplotlib-like steps), from the planned range/axis.
    let step = nice_step_hark(p_hi - p_lo, 6.0);
    let mut ticks: Vec<(f64, String)> = Vec::new();
    let mut tick = (p_lo / step).ceil() * step;
    while tick <= p_hi + step * 1e-9 {
        ticks.push((tick, fmt_price(&spec.symbol, tick)));
        tick += step;
    }

    let x_for_index = |idx: f64| x0 + (idx + 1.0) / domain * (x1 - x0);
    let y_for_price = |price: f64| {
        y1 - (price - p_lo) / (p_hi - p_lo) * (y1 - y0)
    };
    let t_first = bars.first().map(|b| b.time).unwrap_or(0);
    let t_last = bars.last().map(|b| b.time).unwrap_or(1);
    let spacing = if n > 1 {
        ((t_last - t_first) as f64 / (n - 1) as f64).max(1.0)
    } else {
        1.0
    };
    let index_for_time = |time: i64| -> f64 { (time - t_first) as f64 / spacing };
    let index_of_time = |time: i64| -> Option<f64> {
        bars.iter()
            .position(|b| b.time == time)
            .map(|i| i as f64)
    };

    // Plot background.
    canvas.fill(x0, y0, x1, y1, HARK_PANEL);

    // Title (bold, top-left) + subtitle (script fig.text, muted).
    let symbol = if spec.symbol.trim().is_empty() {
        "Chart"
    } else {
        spec.symbol.trim()
    };
    let title = match &spec.title {
        Some(t) if !t.trim().is_empty() => {
            let t = t.trim();
            if t.to_ascii_uppercase()
                .contains(&symbol.to_ascii_uppercase())
            {
                t.to_string()
            } else {
                format!("{t}  {symbol} {}", spec.timeframe)
            }
        }
        _ => format!("{symbol} {}", spec.timeframe),
    };
    canvas.text(12.0, 8.0, &title, 2, HARK_TEXT, true, Align::Left);
    let subtitle = format!(
        "{} - times UTC - Hark analysis, not advice",
        spec.timeframe.to_ascii_uppercase()
    );
    canvas.text(12.0, 40.0, &subtitle, 1, HARK_MUTED, false, Align::Left);

    // Planned chip rects (collision-free, clear of the axis numbers):
    // a price tick label that would be hidden under a chip is skipped
    // instead of half-covered (defensive; the plan keeps chips >= 8 px
    // clear of the axis label area, so this should not trigger).
    let chip_rects: Vec<LabelRect> = plan
        .labels
        .iter()
        .filter(|l| l.chip)
        .map(|l| l.rect)
        .collect();

    // Grid: horizontal at price ticks, vertical every 18 bars.
    for (tick, label) in &ticks {
        let ty = y_for_price(*tick);
        if ty > y0 && ty < y1 {
            canvas.line(x0, ty, x1, ty, HARK_GRID, 1.0, LineStyle::Solid);
            if spec.price_axis_right {
                let label_rect = LabelRect {
                    x: x1 + 10.0,
                    y: ty - 7.0,
                    w: Canvas::text_width_final(label, 1),
                    h: 14.0,
                };
                if !chip_rects.iter().any(|r| label_rect.overlaps(r, 0.0)) {
                    canvas.text(x1 + 10.0, ty - 7.0, label, 1, HARK_TEXT, false, Align::Left);
                }
            } else {
                canvas.text(x0 - 6.0, ty - 7.0, label, 1, HARK_TEXT, false, Align::Right);
            }
        }
    }
    let x_tick_indices: Vec<usize> = (0..n).step_by(18).collect();
    for &idx in &x_tick_indices {
        let tx = x_for_index(idx as f64);
        if tx >= x0 && tx <= x1 {
            canvas.line(tx, y0, tx, y1, HARK_GRID, 1.0, LineStyle::Solid);
        }
    }

    // Candles: wick line + 0.7-slot body.
    let slot = (x1 - x0) / domain;
    let body_half = (slot * 0.35).clamp(0.6, 12.0);
    for (i, bar) in bars.iter().enumerate() {
        let cx = x_for_index(i as f64);
        let color = if bar.close >= bar.open { UP } else { DOWN };
        canvas.line(
            cx,
            y_for_price(bar.high),
            cx,
            y_for_price(bar.low),
            color,
            1.0,
            LineStyle::Solid,
        );
        let oy = y_for_price(bar.open);
        let cy = y_for_price(bar.close);
        let top = oy.min(cy);
        let bot = (oy.max(cy) - top).max(1.2) + top;
        canvas.fill(cx - body_half, top, cx + body_half, bot, color);
    }

    // Manual zones (under the auto overlays), as in the script order the
    // zone patch is drawn after the candles.
    for a in &spec.annotations {
        if let Annotation::Zone {
            from_price,
            to_price,
            from_time,
            to_time,
            color,
            opacity,
            ..
        } = a
        {
            let zx0 = from_time
                .map(|t| x_for_index(index_for_time(t)))
                .unwrap_or(x0);
            let zx1 = to_time
                .map(|t| x_for_index(index_for_time(t)))
                .unwrap_or(x1);
            let (zx0, zx1) = (zx0.clamp(x0, x1), zx1.clamp(x0, x1));
            let zy_top = y_for_price((*from_price).max(*to_price));
            let zy_bot = y_for_price((*from_price).min(*to_price));
            if zx1 > zx0 && zy_bot > zy_top {
                canvas.fill_alpha(
                    zx0,
                    zy_top,
                    zx1,
                    zy_bot,
                    col(color, DOWN),
                    (*opacity).clamp(0.0, 1.0),
                );
            }
        }
    }

    // Auto supply/demand zone: body-top->high (supply) / low->body-bottom
    // (demand) of the LH3/HL3 candle, from that candle to n+5.5 (the
    // script's Rectangle), label "Supply"/"Demand" just outside the zone.
    if spec.auto_zone && analysis.is_none() {
        if let Some(z) = &detected.zone {
            if let Some(idx) = index_of_time(z.time) {
                let down = z.kind == "supply";
                let c = if down { DOWN } else { UP };
                let zx0 = x_for_index(idx - 0.5);
                let zx1 = x_for_index(nf + 5.5).min(x1);
                let zy_top = y_for_price(z.to_price.max(z.from_price));
                let zy_bot = y_for_price(z.to_price.min(z.from_price));
                if zy_bot > zy_top && zx1 > zx0 {
                    canvas.fill_alpha(zx0, zy_top, zx1, zy_bot, c, 0.18);
                }
                // Supply/Demand text is drawn from the label plan
                // (idx + 3 bars in plan_hark, collision-resolved).
                let _ = c;
            }
        }
    }

    // Trendline LH1->LH3 (or HL1->HL3) extended to min(n+3, last+12),
    // lavender, no end dots (script ax.plot). Suppressed in explained
    // mode, where the analysed trendline object is drawn instead.
    if let Some(trend) = detected.trend.as_ref().filter(|_| analysis.is_none()) {
        if trend.points.len() >= 2 {
            let first = &trend.points[0];
            let last = &trend.points[trend.points.len() - 1];
            if let (Some(i0), Some(i1)) = (index_of_time(first.time), index_of_time(last.time))
            {
                let ax = x_for_index(i0);
                let ay = y_for_price(first.price);
                let bx = x_for_index(i1);
                let by = y_for_price(last.price);
                let xe_idx = (nf + 3.0).min(i1 + 12.0);
                let ex = x_for_index(xe_idx);
                let ey = if (bx - ax).abs() > f64::EPSILON {
                    ay + (by - ay) / (bx - ax) * (ex - ax)
                } else {
                    by
                };
                if let Some((sx0, sy0, sx1, sy1)) =
                    clip_segment(ax, ay, ex, ey, x0, y0, x1, y1)
                {
                    canvas.line(sx0, sy0, sx1, sy1, HARK_LAVENDER, 1.4, LineStyle::Solid);
                }
            }
        }
    }

    // LH1..3 / HL1..3 tags are drawn from the label plan (below).

    // BOS: orange dashed segment swing -> break+3, label "BOS <price>".
    // Suppressed in explained mode (the analysed bos/choch object draws it).
    if let Some(bos) = detected.bos.as_ref().filter(|_| analysis.is_none()) {
        if let (Some(j), Some(k)) = (index_of_time(bos.swing_time), index_of_time(bos.time)) {
            let by = y_for_price(bos.swing_price);
            if by >= y0 && by <= y1 {
                let bx0 = x_for_index(j);
                let bx1 = x_for_index(k + 3.0).min(x1);
                canvas.line(bx0, by, bx1, by, HARK_BOS, 1.4, LineStyle::Dashed);
                // BOS text is drawn from the label plan (collision-resolved
                // against the trade chips, e.g. a BOS level at the entry).
            }
        }
    }

    // Manual trendlines / hlines / markers (best-effort within the hark
    // domain; trades are handled below).
    for a in &spec.annotations {
        match a {
            Annotation::Trendline {
                points,
                extend,
                color,
                ..
            } => {
                let c = col(color, HARK_LAVENDER);
                let (ax, ay) = (
                    x_for_index(index_for_time(points[0].time)),
                    y_for_price(points[0].price),
                );
                let (mut bx, mut by) = (
                    x_for_index(index_for_time(points[1].time)),
                    y_for_price(points[1].price),
                );
                if *extend && bx > ax && (bx - ax).abs() > f64::EPSILON {
                    let slope = (by - ay) / (bx - ax);
                    by = ay + slope * (x1 - ax);
                    bx = x1;
                }
                if let Some((sx0, sy0, sx1, sy1)) =
                    clip_segment(ax, ay, bx, by, x0, y0, x1, y1)
                {
                    canvas.line(sx0, sy0, sx1, sy1, c, 1.4, LineStyle::Solid);
                }
            }
            Annotation::Hline {
                price,
                label,
                color,
                style,
            } => {
                let c = col(color, HARK_BOS);
                let hy = y_for_price(*price);
                if hy >= y0 && hy <= y1 {
                    canvas.line(x0, hy, x1, hy, c, 1.2, *style);
                }
                let _ = label; // chip drawn from the label plan
            }
            Annotation::Marker {
                time,
                price,
                text,
                color,
            } => {
                let c = col(color, HARK_LH);
                let mx = x_for_index(index_for_time(*time)).clamp(x0, x1);
                let my = y_for_price(*price).clamp(y0, y1);
                canvas.line(mx, my - 4.0, mx + 4.0, my, c, 1.6, LineStyle::Solid);
                canvas.line(mx + 4.0, my, mx, my + 4.0, c, 1.6, LineStyle::Solid);
                canvas.line(mx, my + 4.0, mx - 4.0, my, c, 1.6, LineStyle::Solid);
                canvas.line(mx - 4.0, my, mx, my - 4.0, c, 1.6, LineStyle::Solid);
                let _ = text; // text drawn from the label plan
            }
            _ => {}
        }
    }

    // Trades: boxes/lines from n-18 to n+8, bordered chips at the right end
    // (script Rectangle/hlines/text with bbox). Pip counts are integers
    // and R:R has one decimal.
    let s_idx = n.saturating_sub(18) as f64;
    let sx = x_for_index(s_idx);
    let ex = x_for_index(e_trade);
    for a in &spec.annotations {
        if let Annotation::Trade {
            entry,
            stop_loss,
            take_profit,
            label,
            ..
        } = a
        {
            let ey = y_for_price(*entry);
            let sy = y_for_price(*stop_loss);
            let ty = y_for_price(*take_profit);
            canvas.fill_alpha(sx, ey.min(sy), ex, ey.max(sy), DOWN, 0.15);
            canvas.fill_alpha(sx, ey.min(ty), ex, ey.max(ty), UP, 0.13);
            canvas.line(sx, ey, ex, ey, HARK_ENTRY, 1.2, LineStyle::Solid);
            canvas.line(sx, sy, ex, sy, DOWN, 1.2, LineStyle::Dashed);
            canvas.line(sx, ty, ex, ty, UP, 1.2, LineStyle::Dashed);
            let _ = label; // chips drawn from the label plan (below)
        }
    }

    // Explained objects: shapes drawn from the analysis itself (zones,
    // levels, analysed trendline/BOS segments, swing discs, trigger
    // diamond, dealing-range dotted lines). With `"legend": true` the
    // numbered badges + legend below reference these by id.
    if let Some(a) = analysis {
        let last_close = bars.last().map_or(0.0, |b| b.close);
        for o in &a.objects {
            let t_idx = |k: usize| -> Option<f64> {
                o.bar_times.get(k).and_then(|t| index_of_time(*t))
            };
            match o.kind.as_str() {
                "order_block" | "fvg" => {
                    if let (Some(i0), Some(lo), Some(hi)) =
                        (t_idx(0), o.prices.first(), o.prices.get(1))
                    {
                        let mid = (lo + hi) / 2.0;
                        let (c, alpha) = if o.kind == "order_block" {
                            (if mid < last_close { UP } else { DOWN }, 0.18)
                        } else {
                            (HARK_LAVENDER, 0.16)
                        };
                        let zx0 = x_for_index(i0 - 0.5).max(x0);
                        let zx1 = x_for_index(nf + 5.5).min(x1);
                        let zy_top = y_for_price(*hi);
                        let zy_bot = y_for_price(*lo);
                        if zy_bot > zy_top && zx1 > zx0 {
                            canvas.fill_alpha(zx0, zy_top, zx1, zy_bot, c, alpha);
                        }
                    }
                }
                "resistance" | "support" | "liquidity" => {
                    if let Some(price) = o.prices.first() {
                        let hy = y_for_price(*price);
                        if hy >= y0 && hy <= y1 {
                            let (c, style) = match o.kind.as_str() {
                                "resistance" => (HARK_LH, LineStyle::Dashed),
                                "support" => (UP, LineStyle::Dashed),
                                _ => (HARK_BOS, LineStyle::Dashed),
                            };
                            canvas.line(x0, hy, x1, hy, c, 1.2, style);
                        }
                    }
                }
                "trendline" => {
                    if let (Some(i0), Some(i1), Some(p0), Some(p1)) = (
                        t_idx(0),
                        o.bar_times.len().checked_sub(1).and_then(&t_idx),
                        o.prices.first(),
                        o.prices.last(),
                    ) {
                        let ax = x_for_index(i0);
                        let ay = y_for_price(*p0);
                        let bx = x_for_index(i1);
                        let by = y_for_price(*p1);
                        let xe = (nf + 3.0).min(i1 + 12.0);
                        let ex = x_for_index(xe);
                        let ey = if (bx - ax).abs() > f64::EPSILON {
                            ay + (by - ay) / (bx - ax) * (ex - ax)
                        } else {
                            by
                        };
                        if let Some((sx0, sy0, sx1, sy1)) =
                            clip_segment(ax, ay, ex, ey, x0, y0, x1, y1)
                        {
                            canvas.line(sx0, sy0, sx1, sy1, HARK_LAVENDER, 1.4, LineStyle::Solid);
                        }
                    }
                }
                "bos" | "choch" => {
                    if let (Some(j), Some(k), Some(price)) = (t_idx(0), t_idx(1), o.prices.first()) {
                        let by = y_for_price(*price);
                        if by >= y0 && by <= y1 {
                            let bx0 = x_for_index(j);
                            let bx1 = x_for_index(k + 3.0).min(x1);
                            canvas.line(bx0, by, bx1, by, HARK_BOS, 1.4, LineStyle::Dashed);
                        }
                    }
                }
                "swing_high" | "swing_low" => {
                    if let (Some(i0), Some(price)) = (t_idx(0), o.prices.first()) {
                        let c = if o.kind == "swing_high" { HARK_LH } else { UP };
                        canvas.disc(
                            x_for_index(i0).clamp(x0, x1),
                            y_for_price(*price).clamp(y0, y1),
                            2.4,
                            c,
                        );
                    }
                }
                "trigger" => {
                    if let (Some(i0), Some(price)) = (t_idx(0), o.prices.first()) {
                        let mx = x_for_index(i0).clamp(x0, x1);
                        let my = y_for_price(*price).clamp(y0, y1);
                        for (dx0, dy0, dx1, dy1) in
                            [(-4.0, -4.0, 0.0, 0.0), (4.0, 0.0, 0.0, 4.0), (0.0, 4.0, -4.0, 0.0), (0.0, -4.0, 4.0, 0.0)]
                        {
                            canvas.line(mx + dx0, my + dy0, mx + dx1, my + dy1, HARK_BOS, 1.6, LineStyle::Solid);
                        }
                    }
                }
                "premium_discount" => {
                    if let (Some(i0), Some(i1)) = (t_idx(0), t_idx(1)) {
                        for price in &o.prices {
                            let hy = y_for_price(*price);
                            if hy >= y0 && hy <= y1 {
                                canvas.line(
                                    x_for_index(i0),
                                    hy,
                                    x_for_index(i1),
                                    hy,
                                    HARK_MUTED,
                                    1.0,
                                    LineStyle::Dotted,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Planned labels last (on top of candles/lines): plain in-plot
    // labels first (BOS/Supply/swing/trend/marker, collision-resolved;
    // numbered badges in explained mode), then bordered chips
    // (trade/hline) inside the plot, clear of the price-axis numbers.
    for l in plan.labels.iter().filter(|l| !l.chip) {
        if l.kind == "explain_badge" {
            let cx = l.rect.x + l.rect.w / 2.0;
            let cy = l.rect.y + l.rect.h / 2.0;
            let r = (l.rect.h / 2.0).max(8.0);
            canvas.disc(cx, cy, r, HARK_LH);
            canvas.text(cx, l.rect.y + 2.0, &l.text, 1, HARK_BG, true, Align::Center);
        } else {
            canvas.text(
                l.rect.x,
                l.rect.y,
                &l.text,
                1,
                l.color,
                l.bold,
                Align::Left,
            );
        }
    }
    for l in plan.labels.iter().filter(|l| l.chip) {
        canvas.chip_bordered(&l.rect, &l.text, l.color, HARK_BG);
    }

    // Date tick labels (every 18 bars, "DD Mon HH:MM" UTC). The mono
    // bitmap labels are wider than the reference font, so a label that
    // would run into its neighbour is skipped (the grid line stays).
    let mut prev_date_rect: Option<LabelRect> = None;
    for &idx in &x_tick_indices {
        if let Some(bar) = bars.get(idx) {
            let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(bar.time, 0)
                .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH);
            let label = dt.format("%d %b %H:%M").to_string();
            let lw = Canvas::text_width_final(&label, 1);
            let lx = (x_for_index(idx as f64) - lw / 2.0).clamp(1.0, (fw as f64 - lw - 1.0).max(1.0));
            let rect = LabelRect { x: lx, y: y1 + 8.0, w: lw, h: 14.0 };
            if prev_date_rect.is_some_and(|pr| rect.overlaps(&pr, 4.0)) {
                continue;
            }
            prev_date_rect = Some(rect);
            canvas.text(
                x_for_index(idx as f64),
                y1 + 8.0,
                &label,
                1,
                HARK_TEXT,
                false,
                Align::Center,
            );
        }
    }

    // Legend panel (explained methods): header + numbered short reasons.
    if let Some(rect) = plan.legend_rect {
        canvas.fill(rect.x, rect.y, rect.x1(), rect.y1(), HARK_PANEL);
        canvas.line(rect.x, rect.y, rect.x1(), rect.y, HARK_GRID, 1.0, LineStyle::Solid);
        canvas.line(rect.x, rect.y1(), rect.x1(), rect.y1(), HARK_GRID, 1.0, LineStyle::Solid);
        canvas.line(rect.x, rect.y, rect.x, rect.y1(), HARK_GRID, 1.0, LineStyle::Solid);
        canvas.line(rect.x1(), rect.y, rect.x1(), rect.y1(), HARK_GRID, 1.0, LineStyle::Solid);
        for (i, line) in plan.legend_lines.iter().enumerate() {
            let bold = i == 0;
            canvas.text(
                rect.x + 8.0,
                rect.y + 5.0 + i as f64 * 15.0,
                line,
                1,
                if bold { HARK_LH } else { HARK_TEXT },
                bold,
                Align::Left,
            );
        }
    }

    // Plot spines in the grid colour.
    canvas.line(x0, y0, x1, y0, HARK_GRID, 1.0, LineStyle::Solid);
    canvas.line(x0, y1, x1, y1, HARK_GRID, 1.0, LineStyle::Solid);
    canvas.line(x0, y0, x0, y1, HARK_GRID, 1.0, LineStyle::Solid);
    canvas.line(x1, y0, x1, y1, HARK_GRID, 1.0, LineStyle::Solid);

    let rows = canvas.to_rgb_rows();
    encode_png(&rows, width, height)
}


// ---------------------------------------------------------------------------
// Target style ("style": "target"): proportional-font SMC chart matching
// migration/charts/reference/TARGET-GBPUSD-smc.png.
// ---------------------------------------------------------------------------

fn target_trim_price(symbol: &str, price: f64) -> String {
    let raw = fmt_price(symbol, price);
    if raw.contains('.') {
        let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    raw
}

fn target_axis_label(symbol: &str, price: f64) -> String {
    if crate::price_decimals(symbol, price) == 5 {
        format!("{price:.3}")
    } else {
        fmt_price(symbol, price)
    }
}

fn target_time_index(bars: &[Bar], time: i64) -> Option<f64> {
    bars.iter()
        .position(|b| b.time == time)
        .map(|i| i as f64)
}

/// Simple ATR over the last `period` true ranges (`0.0` when there is not
/// enough data).
fn target_atr(bars: &[Bar], period: usize) -> f64 {
    if bars.len() < 2 {
        return 0.0;
    }
    let start = bars.len().saturating_sub(period.max(1)).max(1);
    let mut sum = 0.0;
    let mut n = 0usize;
    for i in start..bars.len() {
        let h = bars[i].high;
        let l = bars[i].low;
        let pc = bars[i - 1].close;
        sum += (h - l).max((h - pc).abs()).max((l - pc).abs());
        n += 1;
    }
    if n == 0 {
        0.0
    } else {
        sum / n as f64
    }
}

/// The two/three **major** swings that define the trend, not the last tiny
/// wiggles: the trend origin (the most extreme high/low), the first swing
/// after it that is at least `1.25*ATR` away, and the latest swing beyond
/// that one. Falls back to the detected trend tail when there is no clean
/// three-point structure.
fn target_major_trend(
    bars: &[Bar],
    detected: &Detected,
    atr: f64,
    pip: f64,
    down: bool,
) -> Vec<(f64, f64)> {
    let kind = if down { "high" } else { "low" };
    let mut seq: Vec<&crate::Swing> =
        detected.swings.iter().filter(|s| s.kind == kind).collect();
    seq.sort_by_key(|s| s.time);
    let fallback = || -> Vec<(f64, f64)> {
        detected
            .trend
            .as_ref()
            .map(|t| {
                t.points
                    .iter()
                    .filter_map(|p| target_time_index(bars, p.time).map(|i| (i, p.price)))
                    .collect()
            })
            .unwrap_or_default()
    };
    if seq.len() < 2 {
        return fallback();
    }
    let min_gap = (1.25 * atr).max(4.0 * pip);
    let origin = if down {
        seq.iter().copied().max_by(|a, b| {
            a.price
                .partial_cmp(&b.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    } else {
        seq.iter().copied().min_by(|a, b| {
            a.price
                .partial_cmp(&b.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    };
    let Some(origin) = origin else {
        return fallback();
    };
    let mut mid: Option<&crate::Swing> = None;
    for s in seq.iter().copied() {
        if s.time <= origin.time {
            continue;
        }
        let dist = if down {
            origin.price - s.price
        } else {
            s.price - origin.price
        };
        if dist >= min_gap {
            mid = Some(s);
            break;
        }
    }
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut push = |s: &crate::Swing| {
        if let Some(i) = target_time_index(bars, s.time) {
            pts.push((i, s.price));
        }
    };
    push(origin);
    if let Some(m) = mid {
        if (m.price - origin.price).abs() > f64::EPSILON {
            push(m);
        }
        let mut end: Option<&crate::Swing> = None;
        for s in seq.iter().copied() {
            if s.time <= m.time {
                continue;
            }
            let beyond = if down {
                s.price < m.price - f64::EPSILON
            } else {
                s.price > m.price + f64::EPSILON
            };
            if beyond {
                end = Some(s);
            }
        }
        if let Some(e) = end {
            push(e);
        }
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < f64::EPSILON);
    if pts.len() < 2 {
        return fallback();
    }
    if pts.len() > 3 {
        pts = pts[pts.len() - 3..].to_vec();
    }
    pts
}

/// Target order-block zone from the last opposite candle at `base_idx`: the
/// wick-to-body slice (supply `[body_low, high]`, demand `[low, body_high]`).
/// When the single candle is thinner than a visible minimum (`0.5*ATR`,
/// which also satisfies the hard `0.25*ATR` floor) it merges consecutive
/// same-colour candles, then the surrounding base cluster, taking their
/// full wick ranges. Returns `(lo, hi, earliest_merged_index)`.
fn target_order_block_zone(
    bars: &[Bar],
    base_idx: usize,
    supply: bool,
    atr: f64,
) -> Option<(f64, f64, usize)> {
    let base = bars.get(base_idx)?;
    let (mut lo, mut hi) = if supply {
        (base.open.min(base.close), base.high)
    } else {
        (base.low, base.open.max(base.close))
    };
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let min_h = if atr.is_finite() && atr > 0.0 {
        (0.5 * atr).max(0.25 * atr)
    } else {
        hi - lo
    };
    let union = |lo: &mut f64, hi: &mut f64, b: &Bar| {
        *lo = lo.min(b.low);
        *hi = hi.max(b.high);
    };
    let same = |b: &Bar| {
        if supply {
            b.close >= b.open
        } else {
            b.close < b.open
        }
    };
    let mut start = base_idx;
    let mut i = base_idx;
    while hi - lo < min_h && i > 0 && same(&bars[i - 1]) {
        i -= 1;
        union(&mut lo, &mut hi, &bars[i]);
        start = i;
    }
    // Not enough same-colour candles: widen through the base cluster.
    i = start;
    let mut merged = 0;
    while hi - lo < min_h && i > 0 && merged < 6 {
        i -= 1;
        union(&mut lo, &mut hi, &bars[i]);
        start = i;
        merged += 1;
    }
    Some((lo, hi, start))
}

struct TargetTrend {
    direction: String,
    points: Vec<(f64, f64)>,
}

struct TargetZone {
    from_price: f64,
    to_price: f64,
    start_idx: f64,
    supply: bool,
    label: String,
}

struct TargetBos {
    swing_idx: f64,
    price: f64,
    label: String,
}

struct TargetTrade {
    side: String,
    entry: f64,
    stop_loss: f64,
    take_profit: f64,
    start_idx: f64,
}

struct TargetElements {
    trend: Option<TargetTrend>,
    swing_tags: Vec<(f64, f64, String)>,
    zone: Option<TargetZone>,
    bos: Option<TargetBos>,
    trades: Vec<TargetTrade>,
    legend: Option<String>,
    now_text: Option<String>,
    now_up: bool,
}

fn target_elements(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> TargetElements {
    let nf = bars.len() as f64;
    let last_close = bars.last().map_or(0.0, |b| b.close);
    let atr = target_atr(bars, 14);
    let pip = crate::pip_size(&spec.symbol, last_close.max(1e-9));
    let bias = analysis.map_or("none", |a| a.bias.as_str());
    let down = match bias {
        "sell" => true,
        "buy" => false,
        _ => detected
            .trend
            .as_ref()
            .map_or(true, |t| t.direction == "down"),
    };
    let have_bias = bias == "sell" || bias == "buy" || detected.trend.is_some();
    let mut elems = TargetElements {
        trend: None,
        swing_tags: Vec::new(),
        zone: None,
        bos: None,
        trades: Vec::new(),
        legend: None,
        now_text: None,
        now_up: false,
    };

    // Trendline: the major swings (origin -> mid -> latest), else the
    // analysed trendline object.
    let mut trend_pts: Vec<(f64, f64)> = target_major_trend(bars, detected, atr, pip, down);
    let mut trend_dir: Option<String> = if trend_pts.len() >= 2 {
        Some(if down { "down" } else { "up" }.to_string())
    } else {
        None
    };
    if trend_pts.len() < 2 {
        if let Some(a) = analysis {
            if let Some(o) = a.objects.iter().rev().find(|o| o.kind == "trendline") {
                let pts: Vec<(f64, f64)> = o
                    .bar_times
                    .iter()
                    .zip(o.prices.iter())
                    .filter_map(|(t, p)| target_time_index(bars, *t).map(|i| (i, *p)))
                    .collect();
                if pts.len() >= 2 {
                    let first = pts[0].1;
                    let last = pts[pts.len() - 1].1;
                    trend_dir = Some(if last < first { "down" } else { "up" }.to_string());
                    trend_pts = pts;
                }
            }
        }
    }
    if trend_pts.len() >= 2 {
        let dir = trend_dir.unwrap_or_else(|| {
            if trend_pts[trend_pts.len() - 1].1 < trend_pts[0].1 {
                "down".to_string()
            } else {
                "up".to_string()
            }
        });
        let tag = if dir == "down" { "LH" } else { "HL" };
        for &(idx, price) in &trend_pts {
            elems.swing_tags.push((idx, price, tag.to_string()));
        }
        elems.legend = Some(if dir == "down" {
            "Bearish trendline (lower highs)".to_string()
        } else {
            "Bullish trendline (higher lows)".to_string()
        });
        elems.trend = Some(TargetTrend {
            direction: dir,
            points: trend_pts,
        });
    }

    // Order block / supply-demand zone: locate the base candle, then expand
    // the wick-to-body slice to a visible, ATR-backed box.
    let tf = spec.timeframe.trim().to_ascii_uppercase();
    let mut ob_base: Option<(usize, bool)> = None;
    if let Some(a) = analysis {
        if let Some(o) = a
            .objects
            .iter()
            .rev()
            .find(|o| matches!(o.kind.as_str(), "order_block" | "supply_zone" | "demand_zone"))
        {
            if let Some(base_time) = o.bar_times.first().copied() {
                if let Some(base_idx) = bars.iter().position(|b| b.time == base_time) {
                    let supply = if o.kind == "supply_zone" {
                        true
                    } else if o.kind == "demand_zone" {
                        false
                    } else {
                        match a.bias.as_str() {
                            "sell" => true,
                            "buy" => false,
                            _ => down,
                        }
                    };
                    ob_base = Some((base_idx, supply));
                }
            }
        }
    }
    if ob_base.is_none() {
        if let Some(z) = detected.auto_zone.as_ref().or(detected.zone.as_ref()) {
            if let Some(base_idx) = bars.iter().position(|b| b.time == z.time) {
                ob_base = Some((base_idx, z.kind == "supply"));
            }
        }
    }
    if let Some((base_idx, supply)) = ob_base {
        if let Some((lo, hi, start)) = target_order_block_zone(bars, base_idx, supply, atr) {
            elems.zone = Some(TargetZone {
                from_price: lo,
                to_price: hi,
                start_idx: start as f64,
                supply,
                label: format!(
                    "{tf} {} / OB {}-{}",
                    if supply { "supply" } else { "demand" },
                    target_trim_price(&spec.symbol, lo),
                    target_trim_price(&spec.symbol, hi)
                ),
            });
        }
    }

    // BOS/CHoCH: dotted white level + "BOS: broke <day> <low|high> <price>".
    if let Some(a) = analysis {
        if let Some(o) = a
            .objects
            .iter()
            .rev()
            .find(|o| matches!(o.kind.as_str(), "bos" | "choch"))
        {
            if let (Some(price), Some(swing_t)) = (o.prices.first().copied(), o.bar_times.first().copied()) {
                let swing_idx = target_time_index(bars, swing_t).unwrap_or(0.0);
                let side = if a.bias == "buy" {
                    "high"
                } else if a.bias == "sell" {
                    "low"
                } else if detected.bos.as_ref().is_some_and(|b| b.direction == "up") {
                    "high"
                } else {
                    "low"
                };
                let day = chrono::DateTime::<chrono::Utc>::from_timestamp(swing_t, 0)
                    .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
                    .format("%d %b")
                    .to_string();
                elems.bos = Some(TargetBos {
                    swing_idx,
                    price,
                    label: format!(
                        "BOS: broke {} {} {}",
                        day,
                        side,
                        fmt_price(&spec.symbol, price)
                    ),
                });
            }
        }
    }
    if elems.bos.is_none() {
        if let Some(b) = &detected.bos {
            let swing_idx = target_time_index(bars, b.swing_time).unwrap_or(0.0);
            let day = chrono::DateTime::<chrono::Utc>::from_timestamp(b.swing_time, 0)
                .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
                .format("%d %b")
                .to_string();
            let side = if b.direction == "up" { "high" } else { "low" };
            elems.bos = Some(TargetBos {
                swing_idx,
                price: b.swing_price,
                label: format!(
                    "BOS: broke {} {} {}",
                    day,
                    side,
                    fmt_price(&spec.symbol, b.swing_price)
                ),
            });
        }
    }

    // Trade plan: the target style always draws one when a bias and an OB
    // exist. Entry at the OB near edge, SL beyond the far edge + buffer, TP
    // at the next opposite swing/liquidity or the 1:2 minimum, whichever is
    // further. Explicit trade annotations remain the fallback when no OB
    // anchors a plan.
    if have_bias {
        if let Some(z) = &elems.zone {
            let (entry, far) = if z.supply {
                (z.from_price.min(z.to_price), z.from_price.max(z.to_price))
            } else {
                (z.from_price.max(z.to_price), z.from_price.min(z.to_price))
            };
            let buffer = (0.15 * atr).max(2.0 * pip);
            let stop_loss = if z.supply { far + buffer } else { far - buffer };
            let risk = (stop_loss - entry).abs();
            let base_tp = if z.supply {
                entry - 2.0 * risk
            } else {
                entry + 2.0 * risk
            };
            let opp = crate::analysis::opposite_unbroken_swing(
                bars,
                &detected.swings,
                !z.supply,
                entry,
            )
            .map(|s| s.price);
            let take_profit = match opp {
                Some(p) if (p - entry).abs() >= (base_tp - entry).abs() => p,
                _ => base_tp,
            };
            elems.trades.push(TargetTrade {
                side: if z.supply { "sell" } else { "buy" }.to_string(),
                entry,
                stop_loss,
                take_profit,
                start_idx: z.start_idx.min((nf - 1.0).max(0.0)),
            });
        }
    }
    if elems.trades.is_empty() {
        for a in &spec.annotations {
            if let Annotation::Trade {
                side,
                entry,
                stop_loss,
                take_profit,
                time,
                ..
            } = a
            {
                let start_idx = time
                    .and_then(|t| target_time_index(bars, t))
                    .unwrap_or_else(|| (nf - 18.0).max(0.0));
                elems.trades.push(TargetTrade {
                    side: side.clone(),
                    entry: *entry,
                    stop_loss: *stop_loss,
                    take_profit: *take_profit,
                    start_idx: start_idx.min((nf - 1.0).max(0.0)),
                });
            }
        }
    }

    // "now <close> (new low/high <extreme>)" note.
    let up = elems
        .trend
        .as_ref()
        .is_some_and(|t| t.direction == "up")
        || analysis.is_some_and(|a| a.bias == "buy");
    if let Some(last) = bars.last() {
        let extreme = if up {
            bars.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max)
        } else {
            bars.iter().map(|b| b.low).fold(f64::INFINITY, f64::min)
        };
        elems.now_up = up;
        elems.now_text = Some(format!(
            "now {} ({} {})",
            fmt_price(&spec.symbol, last.close),
            if up { "new high" } else { "new low" },
            fmt_price(&spec.symbol, extreme)
        ));
    }
    elems
}

pub(crate) struct TargetPlan {
    pub width: u32,
    pub height: u32,
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
    pub bar_x0: f64,
    pub bar_x1: f64,
    pub line_end: f64,
    pub p_lo: f64,
    pub p_hi: f64,
    pub ticks: Vec<(f64, String)>,
    pub day_ticks: Vec<(usize, f64, String)>,
    pub axis_label_rect: LabelRect,
    pub plot_rect: LabelRect,
    pub zone_rect: Option<LabelRect>,
    pub labels: Vec<PlannedLabel>,
}

impl TargetPlan {
    fn y_for_price(&self, price: f64) -> f64 {
        if (self.p_hi - self.p_lo).abs() < f64::EPSILON {
            return (self.y0 + self.y1) / 2.0;
        }
        self.y1 - (price - self.p_lo) / (self.p_hi - self.p_lo) * (self.y1 - self.y0)
    }
}

fn target_trade_texts(
    symbol: &str,
    trade: &TargetTrade,
) -> [(String, [u8; 3], f64); 3] {
    let side = if trade.side.eq_ignore_ascii_case("buy") {
        "BUY"
    } else {
        "SELL"
    };
    [
        (
            format!("STOP LOSS {}", fmt_price(symbol, trade.stop_loss)),
            DOWN,
            trade.stop_loss,
        ),
        (
            format!("{side} LIMIT {}", fmt_price(symbol, trade.entry)),
            TARGET_ENTRY,
            trade.entry,
        ),
        (
            format!("TAKE PROFIT {}", fmt_price(symbol, trade.take_profit)),
            TARGET_GREEN,
            trade.take_profit,
        ),
    ]
}

fn place_in_column(
    mut rect: LabelRect,
    obstacles: &[LabelRect],
    bounds: LabelRect,
    gap: f64,
) -> LabelRect {
    let max_y = (bounds.y1() - rect.h).max(bounds.y);
    let desired_y = rect.y.clamp(bounds.y, max_y);
    let step = rect.h + gap;
    let max_k = ((bounds.h / step).ceil() as i32).max(1);
    for k in 0..=max_k {
        for sign in [1.0f64, -1.0] {
            let y = (desired_y + sign * k as f64 * step).clamp(bounds.y, max_y);
            rect.y = y;
            if obstacles.iter().all(|o| !rect.overlaps(o, gap)) {
                return rect;
            }
            if k == 0 {
                break;
            }
        }
    }
    rect.y = desired_y;
    rect
}

pub(crate) fn plan_target(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> Result<TargetPlan> {
    let width = spec.width.unwrap_or(1540).clamp(400, 2400);
    let height = spec.height.unwrap_or(825).clamp(300, 1600);
    let fw = width as f64;
    let fh = height as f64;
    let n = bars.len();
    if n == 0 {
        return Err(ChartError::Render("no finite prices".into()));
    }
    let nf = n as f64;
    let elems = target_elements(spec, bars, detected, analysis);

    let mut p_lo = f64::INFINITY;
    let mut p_hi = f64::NEG_INFINITY;
    for b in bars {
        p_lo = p_lo.min(b.low);
        p_hi = p_hi.max(b.high);
    }
    for tr in &elems.trades {
        p_lo = p_lo.min(tr.entry).min(tr.stop_loss).min(tr.take_profit);
        p_hi = p_hi.max(tr.entry).max(tr.stop_loss).max(tr.take_profit);
    }
    if let Some(z) = &elems.zone {
        p_lo = p_lo.min(z.from_price).min(z.to_price);
        p_hi = p_hi.max(z.from_price).max(z.to_price);
    }
    if let Some(b) = &elems.bos {
        p_lo = p_lo.min(b.price);
        p_hi = p_hi.max(b.price);
    }
    if let Some(tr) = &elems.trend {
        for &(_, p) in &tr.points {
            p_lo = p_lo.min(p);
            p_hi = p_hi.max(p);
        }
        // Include the projected line end so a steep line still fits inside
        // the plot with headroom instead of running off the bottom.
        if tr.points.len() >= 2 {
            let (i0, p0) = tr.points[0];
            let (il, pl) = tr.points[tr.points.len() - 1];
            if (il - i0).abs() > f64::EPSILON {
                let end_idx = (nf - 1.0) * 1.15;
                let pe = p0 + (pl - p0) * (end_idx - i0) / (il - i0);
                if pe.is_finite() {
                    p_lo = p_lo.min(pe);
                    p_hi = p_hi.max(pe);
                }
            }
        }
    }
    if !p_lo.is_finite() || !p_hi.is_finite() {
        return Err(ChartError::Render("no finite prices".into()));
    }
    if (p_hi - p_lo).abs() < f64::EPSILON {
        p_lo -= 0.5;
        p_hi += 0.5;
    }
    let pad = (p_hi - p_lo) * 0.06;
    p_lo -= pad;
    p_hi += pad;

    let step = nice_step_hark(p_hi - p_lo, 6.0);
    let mut ticks: Vec<(f64, String)> = Vec::new();
    let mut tick = (p_lo / step).ceil() * step;
    while tick <= p_hi + step * 1e-9 {
        let clean = if tick.abs() < step * 1e-9 { 0.0 } else { tick };
        ticks.push((clean, target_axis_label(&spec.symbol, clean)));
        tick += step;
    }
    let tick_w = ticks
        .iter()
        .map(|(_, l)| target_text_width(l, 14.0, false))
        .fold(0.0f64, f64::max);
    let x0 = (tick_w + 32.0).max(fw * 72.0 / 1540.0).min(fw * 0.25);
    let x1 = fw - (fw * 84.0 / 1540.0).max(24.0);
    let y0 = (fh * 41.0 / 825.0).max(30.0);
    let y1 = fh - (fh * 42.0 / 825.0).max(22.0);
    let plot_rect = LabelRect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(1.0),
        h: (y1 - y0).max(1.0),
    };
    let axis_label_rect = LabelRect {
        x: 0.0,
        y: y0,
        w: (x0 - 12.0).max(0.0),
        h: (y1 - y0).max(0.0),
    };
    let bar_x0 = x0 + 10.0;
    let bar_x1 = x0 + (x1 - x0) * 0.77;

    // Day ticks at UTC day boundaries (weekends compressed because x is by
    // bar index); label each day at its bar-span midpoint so the labels are
    // evenly distributed, drop a partial leading day, and skip tiny days /
    // labels that would crowd their neighbour.
    let mut groups: Vec<(String, String, usize, usize)> = Vec::new();
    for (i, b) in bars.iter().enumerate() {
        let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(b.time, 0)
            .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH);
        let key = dt.format("%Y-%m-%d").to_string();
        if let Some(last) = groups.last_mut() {
            if last.0 == key {
                last.3 += 1;
                continue;
            }
        }
        groups.push((key, dt.format("%d %b").to_string(), i, 1));
    }
    let start_group = if groups.first().is_some_and(|g| g.2 == 0 && g.3 < 18) {
        1
    } else {
        0
    };
    let mut day_ticks: Vec<(usize, f64, String)> = Vec::new();
    let mut prev_day: Option<(f64, f64)> = None;
    for (key, label, idx, count) in groups.iter().skip(start_group) {
        let _ = key;
        if *idx != 0 && *count < 4 {
            continue;
        }
        let mid = *idx as f64 + (*count as f64 - 1.0) / 2.0;
        let x = if n <= 1 {
            (bar_x0 + bar_x1) / 2.0
        } else {
            bar_x0 + mid / (nf - 1.0) * (bar_x1 - bar_x0)
        };
        let w = target_text_width(label, 14.0, false);
        if let Some((px, pw)) = prev_day {
            if (x - px).abs() < (w + pw) / 2.0 + 10.0 {
                continue;
            }
        }
        prev_day = Some((x, w));
        day_ticks.push((*idx, mid, label.clone()));
    }

    let bounds = LabelRect {
        x: x0 + 2.0,
        y: y0 + 2.0,
        w: (x1 - x0 - 4.0).max(0.0),
        h: (y1 - y0 - 4.0).max(0.0),
    };
    let mut labels: Vec<PlannedLabel> = Vec::new();
    let mut obstacles: Vec<LabelRect> = Vec::new();

    // Legend box (top-right) is fixed; trade labels resolve around it.
    let legend_label = elems.legend.clone();
    if let Some(text) = &legend_label {
        let tw = target_text_width(text, 14.0, false);
        let box_w = 56.0 + tw;
        let box_h = 27.0;
        let bx = (x1 - 9.0 - box_w).max(x0 + 2.0);
        let by = (y0 + 6.0).min((y1 - box_h - 2.0).max(y0 + 2.0));
        let rect = LabelRect {
            x: bx,
            y: by,
            w: box_w,
            h: box_h,
        };
        labels.push(PlannedLabel {
            text: text.clone(),
            rect,
            color: TARGET_WHITE,
            kind: "legend",
            bold: false,
            chip: false,
            size: 14.0,
        });
        obstacles.push(rect);
    }

    // Trade label column width determines where the projected lines end.
    let mut trade_texts: Vec<(String, [u8; 3], f64)> = Vec::new();
    for tr in &elems.trades {
        for (text, color, price) in target_trade_texts(&spec.symbol, tr) {
            trade_texts.push((text, color, price));
        }
    }
    let max_trade_w = trade_texts
        .iter()
        .map(|(t, _, _)| target_text_width(t, 13.0, true))
        .fold(0.0f64, f64::max);
    let label_right = x1 - 6.0;
    let line_end = if max_trade_w > 0.0 {
        (label_right - max_trade_w - 6.0).max(bar_x1 + 20.0)
    } else {
        x1 - 18.0
    };

    let y_for_price = |price: f64| {
        if (p_hi - p_lo).abs() < f64::EPSILON {
            (y0 + y1) / 2.0
        } else {
            y1 - (price - p_lo) / (p_hi - p_lo) * (y1 - y0)
        }
    };
    let x_for_index = |idx: f64| -> f64 {
        if n <= 1 {
            (bar_x0 + bar_x1) / 2.0
        } else {
            bar_x0 + idx / (nf - 1.0) * (bar_x1 - bar_x0)
        }
    };
    let zone_rect = elems.zone.as_ref().and_then(|z| {
        let zx0 = x_for_index(z.start_idx - 0.5).max(x0);
        let zx1 = line_end.min(x1);
        let zy_top = y_for_price(z.from_price.max(z.to_price));
        let zy_bot = y_for_price(z.from_price.min(z.to_price));
        (zx1 > zx0 && zy_bot >= zy_top).then_some(LabelRect {
            x: zx0,
            y: zy_top,
            w: zx1 - zx0,
            h: zy_bot - zy_top,
        })
    });
    if let Some(rect) = zone_rect {
        obstacles.push(rect);
    }
    let zone_box_index = zone_rect.map(|_| obstacles.len() - 1);

    // Trade labels: right-aligned column, vertically de-overlapped while
    // preserving the exact right edge.
    let mut trade_desired: Vec<(String, [u8; 3], LabelRect)> = Vec::new();
    for (text, color, price) in trade_texts {
        let w = target_text_width(&text, 13.0, true);
        let h = target_line_h(13.0);
        let y = (y_for_price(price) - h / 2.0).clamp(bounds.y, (bounds.y1() - h).max(bounds.y));
        trade_desired.push((
            text,
            color,
            LabelRect {
                x: label_right - w,
                y,
                w,
                h,
            },
        ));
    }
    trade_desired.sort_by(|a, b| {
        a.2.y
            .partial_cmp(&b.2.y)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (text, color, desired) in trade_desired {
        let rect = place_in_column(desired, &obstacles, bounds, 6.0);
        obstacles.push(rect);
        labels.push(PlannedLabel {
            text,
            rect,
            color,
            kind: "trade_label",
            bold: true,
            chip: false,
            size: 13.0,
        });
    }

    // Zone label inside the zone rectangle (right side, vertically centred).
    if let Some(z) = &elems.zone {
        let zy_top = y_for_price(z.from_price.max(z.to_price));
        let zy_bot = y_for_price(z.from_price.min(z.to_price));
        let h = target_line_h(13.0);
        let tw = target_text_width(&z.label, 13.0, false);
        let desired = LabelRect {
            x: (line_end - 8.0 - tw).max(x0 + 4.0),
            y: (((zy_top + zy_bot) / 2.0 - h / 2.0)
                .clamp(zy_top + 2.0, (zy_bot - h - 2.0).max(zy_top + 2.0)))
            .clamp(bounds.y, (bounds.y1() - h).max(bounds.y)),
            w: tw,
            h,
        };
        let anchor = (
            desired.x + desired.w / 2.0,
            desired.y + desired.h / 2.0,
        );
        let zone_obstacles: Vec<LabelRect> = obstacles
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != zone_box_index)
            .map(|(_, r)| *r)
            .collect();
        let rect = crate::resolve_label_rect(&desired, anchor, &zone_obstacles, bounds, 6.0);
        obstacles.push(rect);
        labels.push(PlannedLabel {
            text: z.label.clone(),
            rect,
            color: if z.supply {
                TARGET_ZONE_SUPPLY_TEXT
            } else {
                TARGET_ZONE_DEMAND_TEXT
            },
            kind: "zone",
            bold: false,
            chip: false,
            size: 13.0,
        });
    }

    // Trend swing tags ("LH"/"HL") — bold amber above highs / below lows.
    if let Some(tr) = &elems.trend {
        let down = tr.direction == "down";
        for (idx, price, tag) in &elems.swing_tags {
            let sx = if n <= 1 {
                (bar_x0 + bar_x1) / 2.0
            } else {
                bar_x0 + *idx / (nf - 1.0) * (bar_x1 - bar_x0)
            };
            let sy = y_for_price(*price);
            let tw = target_text_width(tag, 14.0, true);
            let h = target_line_h(14.0);
            let desired = if down {
                LabelRect {
                    x: sx - tw / 2.0,
                    y: sy - h - 8.0,
                    w: tw,
                    h,
                }
            } else {
                LabelRect {
                    x: sx - tw / 2.0,
                    y: sy + 8.0,
                    w: tw,
                    h,
                }
            };
            let rect = crate::resolve_label_rect(&desired, (sx, sy), &obstacles, bounds, 6.0);
            obstacles.push(rect);
            labels.push(PlannedLabel {
                text: tag.clone(),
                rect,
                color: TARGET_LH,
                kind: "swing",
                bold: true,
                chip: false,
                size: 14.0,
            });
        }
    }

    // BOS text above the dotted level.
    if let Some(b) = &elems.bos {
        let ly = y_for_price(b.price);
        if ly >= y0 && ly <= y1 {
            let sx = if n <= 1 {
                (bar_x0 + bar_x1) / 2.0
            } else {
                bar_x0 + b.swing_idx / (nf - 1.0) * (bar_x1 - bar_x0)
            };
            let tw = target_text_width(&b.label, 14.0, false);
            let h = target_line_h(14.0);
            let desired = LabelRect {
                x: (sx + 22.0).min((x1 - tw - 2.0).max(x0 + 2.0)),
                y: ly - h - 6.0,
                w: tw,
                h,
            };
            let rect = crate::resolve_label_rect(&desired, (sx, ly), &obstacles, bounds, 6.0);
            obstacles.push(rect);
            labels.push(PlannedLabel {
                text: b.label.clone(),
                rect,
                color: TARGET_BOS_TEXT,
                kind: "bos",
                bold: false,
                chip: false,
                size: 14.0,
            });
        }
    }

    // "now ..." note near the last candle.
    if let Some(now) = &elems.now_text {
        if let Some(last) = bars.last() {
            let last_idx = nf - 1.0;
            let last_x = if n <= 1 {
                (bar_x0 + bar_x1) / 2.0
            } else {
                bar_x0 + last_idx / (nf - 1.0) * (bar_x1 - bar_x0)
            };
            let tw = target_text_width(now, 14.0, false);
            let h = target_line_h(14.0);
            let y_low = y_for_price(last.low);
            let y_high = y_for_price(last.high);
            let desired_y = if elems.now_up {
                (y_high - h - 16.0).min(y0 + 10.0)
            } else {
                (y_low + 16.0).max(y1 - h - 12.0)
            };
            let desired = LabelRect {
                x: last_x - tw / 2.0,
                y: desired_y,
                w: tw,
                h,
            };
            let slot = if n > 1 {
                (bar_x1 - bar_x0) / (nf - 1.0)
            } else {
                bar_x1 - bar_x0
            };
            let bar_w = (slot * 0.9).max(6.0);
            let mut obs = obstacles.clone();
            obs.push(LabelRect {
                x: last_x - bar_w / 2.0,
                y: y_high.min(y_low) - 2.0,
                w: bar_w,
                h: (y_low - y_high).abs() + 4.0,
            });
            let anchor = (last_x, desired.y + h / 2.0);
            let rect = crate::resolve_label_rect(&desired, anchor, &obs, bounds, 6.0);
            obstacles.push(rect);
            labels.push(PlannedLabel {
                text: now.clone(),
                rect,
                color: TARGET_WHITE,
                kind: "now",
                bold: false,
                chip: false,
                size: 14.0,
            });
        }
    }

    Ok(TargetPlan {
        width,
        height,
        x0,
        x1,
        y0,
        y1,
        bar_x0,
        bar_x1,
        line_end,
        p_lo,
        p_hi,
        ticks,
        day_ticks,
        axis_label_rect,
        plot_rect,
        zone_rect,
        labels,
    })
}

fn draw_target(
    spec: &ChartSpec,
    bars: &[Bar],
    detected: &Detected,
    analysis: Option<&Analysis>,
) -> Result<Vec<u8>> {
    let plan = plan_target(spec, bars, detected, analysis)?;
    let (width, height) = (plan.width, plan.height);
    let mut canvas = Canvas::new(width as i32 * SS, height as i32 * SS, TARGET_BG);
    let (x0, x1, y0, y1) = (plan.x0, plan.x1, plan.y0, plan.y1);
    let n = bars.len();
    let nf = n as f64;
    let elems = target_elements(spec, bars, detected, analysis);
    let x_for_index = |idx: f64| -> f64 {
        if n <= 1 {
            (plan.bar_x0 + plan.bar_x1) / 2.0
        } else {
            plan.bar_x0 + idx / (nf - 1.0) * (plan.bar_x1 - plan.bar_x0)
        }
    };
    let y_for_price = |price: f64| plan.y_for_price(price);

    // Subtle grid: horizontal at price ticks, vertical at day starts.
    for (tick, _) in &plan.ticks {
        let ty = y_for_price(*tick);
        if ty > y0 && ty < y1 {
            canvas.fill(x0 + 1.0, ty.floor(), x1, ty.floor() + 1.0, TARGET_GRID);
        }
    }
    for (idx, _, _) in &plan.day_ticks {
        let tx = x_for_index(*idx as f64);
        if tx > x0 && tx < x1 {
            canvas.fill(tx.floor(), y0 + 1.0, tx.floor() + 1.0, y1, TARGET_GRID);
        }
    }

    // Candles.
    let slot = if n > 1 {
        (plan.bar_x1 - plan.bar_x0) / (nf - 1.0)
    } else {
        plan.bar_x1 - plan.bar_x0
    };
    let body_half = (slot * 0.35).clamp(1.0, 6.0);
    for (i, bar) in bars.iter().enumerate() {
        let cx = x_for_index(i as f64);
        let color = if bar.close >= bar.open { UP } else { DOWN };
        let yh = y_for_price(bar.high);
        let yl = y_for_price(bar.low);
        canvas.line(cx, yh, cx, yl, color, 1.0, LineStyle::Solid);
        let yo = y_for_price(bar.open);
        let yc = y_for_price(bar.close);
        let top = yo.min(yc);
        let bot = yo.max(yc).max(top + 1.0);
        canvas.fill(cx - body_half, top, cx + body_half, bot, color);
    }

    // Order block / supply-demand zone (translucent box with borders).
    if let Some(z) = &elems.zone {
        let zx0 = x_for_index(z.start_idx - 0.5).max(x0);
        let zx1 = plan.line_end.min(x1);
        let zy_top = y_for_price(z.from_price.max(z.to_price));
        let zy_bot = y_for_price(z.from_price.min(z.to_price));
        if zx1 > zx0 && zy_bot >= zy_top {
            let c = if z.supply { DOWN } else { TARGET_GREEN };
            canvas.fill_alpha(zx0, zy_top, zx1, zy_bot, c, 0.22);
            // Thin border so a small OB still reads as a box.
            canvas.fill_alpha(zx0, zy_top, zx1, zy_top + 1.0, c, 0.6);
            canvas.fill_alpha(zx0, (zy_bot - 1.0).max(zy_top), zx1, zy_bot, c, 0.6);
        }
    }

    // Trendline through the lower highs / higher lows, extended right.
    if let Some(tr) = &elems.trend {
        if tr.points.len() >= 2 {
            let (i0, p0) = tr.points[0];
            let (i1, p1) = tr.points[tr.points.len() - 1];
            let ax = x_for_index(i0);
            let ay = y_for_price(p0);
            let bx = x_for_index(i1);
            let by = y_for_price(p1);
            let ex = plan.line_end;
            let ey = if (bx - ax).abs() > f64::EPSILON {
                ay + (by - ay) / (bx - ax) * (ex - ax)
            } else {
                by
            };
            if let Some((sx0, sy0, sx1, sy1)) =
                clip_segment(ax, ay, ex, ey, x0, y0, x1, y1)
            {
                canvas.line(sx0, sy0, sx1, sy1, TARGET_TREND, 1.6, LineStyle::Dashed);
            }
        }
    }

    // BOS dotted white level from the broken swing to the last bar.
    if let Some(b) = &elems.bos {
        let ly = y_for_price(b.price);
        if ly >= y0 && ly <= y1 {
            let bx0 = x_for_index(b.swing_idx).clamp(x0, x1);
            let bx1 = plan.bar_x1.clamp(x0, x1);
            canvas.line(bx0, ly, bx1, ly, TARGET_BOS_TEXT, 1.2, LineStyle::Dotted);
        }
    }

    // Trade levels: solid lines from near the entry bar into the right margin.
    for tr in &elems.trades {
        let sx = x_for_index(tr.start_idx).clamp(x0, plan.line_end);
        let ex = plan.line_end;
        let sy = y_for_price(tr.stop_loss);
        let ey = y_for_price(tr.entry);
        let ty = y_for_price(tr.take_profit);
        canvas.line(sx, sy, ex, sy, DOWN, 1.5, LineStyle::Solid);
        canvas.line(sx, ey, ex, ey, TARGET_ENTRY, 1.5, LineStyle::Solid);
        canvas.line(sx, ty, ex, ty, TARGET_GREEN, 1.5, LineStyle::Solid);
    }

    // Legend box top-right with the dashed trendline sample + label.
    if let Some(l) = plan.labels.iter().find(|l| l.kind == "legend") {
        let box_rect = l.rect;
        canvas.fill(
            box_rect.x,
            box_rect.y,
            box_rect.x1(),
            box_rect.y1(),
            TARGET_LEGEND_BG,
        );
        canvas.fill(
            box_rect.x,
            box_rect.y,
            box_rect.x1(),
            box_rect.y + 1.0,
            TARGET_LEGEND_BORDER,
        );
        canvas.fill(
            box_rect.x,
            box_rect.y1() - 1.0,
            box_rect.x1(),
            box_rect.y1(),
            TARGET_LEGEND_BORDER,
        );
        canvas.fill(
            box_rect.x,
            box_rect.y,
            box_rect.x + 1.0,
            box_rect.y1(),
            TARGET_LEGEND_BORDER,
        );
        canvas.fill(
            box_rect.x1() - 1.0,
            box_rect.y,
            box_rect.x1(),
            box_rect.y1(),
            TARGET_LEGEND_BORDER,
        );
        let cy = box_rect.y + box_rect.h / 2.0;
        canvas.line(
            box_rect.x + 12.0,
            cy,
            box_rect.x + 32.0,
            cy,
            TARGET_TREND,
            1.8,
            LineStyle::Dashed,
        );
        let h = target_line_h(14.0);
        canvas.ttf_text(
            box_rect.x + 46.0,
            cy - h / 2.0,
            &l.text,
            14.0,
            [245, 245, 245],
            false,
            Align::Left,
        );
    }

    // Planned labels on top of candles/lines (legend drawn above).
    for l in plan.labels.iter().filter(|l| l.kind != "legend") {
        canvas.ttf_text(
            l.rect.x,
            l.rect.y,
            &l.text,
            l.size,
            l.color,
            l.bold,
            Align::Left,
        );
    }

    // Title, centred over the plot area.
    let symbol = if spec.symbol.trim().is_empty() {
        "Chart"
    } else {
        spec.symbol.trim()
    };
    let title = match &spec.title {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => {
            let bias = analysis
                .map(|a| a.bias.as_str())
                .filter(|b| *b != "none")
                .unwrap_or("no");
            let method = match spec.method {
                crate::AnalysisMethod::Smc => "SMC",
                crate::AnalysisMethod::PriceAction => "price action",
                crate::AnalysisMethod::SmcLite => "smc lite",
            };
            let date = bars
                .last()
                .and_then(|b| chrono::DateTime::<chrono::Utc>::from_timestamp(b.time, 0))
                .map(|d| d.format("%d %b %Y").to_string())
                .unwrap_or_default();
            format!(
                "{symbol} {} - {method} {bias} setup - {date} (cTrader demo feed)",
                spec.timeframe.trim().to_ascii_uppercase()
            )
        }
    };
    let title_h = target_line_h(20.0);
    let title_y = (y0 - title_h - 5.0).max(2.0);
    canvas.ttf_text(
        (x0 + x1) / 2.0,
        title_y,
        &title,
        20.0,
        TARGET_WHITE,
        false,
        Align::Center,
    );

    // Price axis on the left (3 decimals for 5-digit FX pairs).
    for (tick, label) in &plan.ticks {
        let ty = y_for_price(*tick);
        if ty >= y0 && ty <= y1 {
            let h = target_line_h(14.0);
            canvas.ttf_text(
                x0 - 12.0,
                ty - h / 2.0,
                label,
                14.0,
                TARGET_TEXT,
                false,
                Align::Right,
            );
        }
    }

    // Date axis at the bottom ("08 Dec", "09 Dec", ...), one per day at the
    // day's bar-span midpoint.
    for (_, mid, label) in &plan.day_ticks {
        let tx = x_for_index(*mid);
        canvas.ttf_text(
            tx,
            y1 + 8.0,
            label,
            14.0,
            TARGET_TEXT,
            false,
            Align::Center,
        );
    }

    // Thin bordered plot frame.
    let bx0 = x0.floor();
    let by0 = y0.floor();
    let bx1 = x1.floor();
    let by1 = y1.floor();
    canvas.fill(bx0, by0, bx1 + 1.0, by0 + 1.0, TARGET_BORDER);
    canvas.fill(bx0, by1, bx1 + 1.0, by1 + 1.0, TARGET_BORDER);
    canvas.fill(bx0, by0, bx0 + 1.0, by1 + 1.0, TARGET_BORDER);
    canvas.fill(bx1, by0, bx1 + 1.0, by1 + 1.0, TARGET_BORDER);

    let rows = canvas.to_rgb_rows();
    encode_png(&rows, width, height)
}

fn format_utc_time(epoch_secs: i64, span_secs: i64) -> String {
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(epoch_secs, 0)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH);
    if span_secs > 45 * 86_400 {
        dt.format("%Y-%m-%d").to_string()
    } else if span_secs > 3 * 86_400 {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%d %H:%M").to_string()
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;
    use crate::Swing;

    fn bar(time: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
        Bar {
            time,
            open,
            high,
            low,
            close,
        }
    }

    #[test]
    fn target_order_block_zone_reaches_atr_floor() {
        // Ten normal-range up candles, then a razor-thin up base. The single
        // candle is far below the visible minimum, so the helper must merge
        // neighbouring candles until the box clears 0.25*ATR.
        let mut bars = Vec::new();
        for i in 0..10i64 {
            let base = 1.3000 + i as f64 * 0.0002;
            bars.push(bar(
                i * 3600,
                base,
                base + 0.0008,
                base - 0.0008,
                base + 0.0002,
            ));
        }
        bars.push(bar(10 * 3600, 1.3020, 1.30202, 1.30198, 1.30201));
        let atr = target_atr(&bars, 14);
        assert!(atr > 0.0, "atr must be positive: {atr}");
        let (lo, hi, start) =
            target_order_block_zone(&bars, 10, true, atr).expect("zone");
        assert!(
            hi - lo >= 0.25 * atr,
            "zone height {} below 0.25*ATR {}",
            hi - lo,
            0.25 * atr
        );
        assert!(start < 10, "thin base should merge earlier candles");
    }

    #[test]
    fn target_major_trend_picks_origin_mid_and_latest() {
        let bars: Vec<Bar> = (0..10i64)
            .map(|i| bar(i * 3600, 1.2900, 1.2910, 1.2890, 1.2900))
            .collect();
        let swings = vec![
            Swing {
                time: bars[2].time,
                price: 1.3000,
                kind: "high".into(),
                label: "HH".into(),
            },
            Swing {
                time: bars[5].time,
                price: 1.2980,
                kind: "high".into(),
                label: "LH".into(),
            },
            Swing {
                time: bars[8].time,
                price: 1.2960,
                kind: "high".into(),
                label: "LH".into(),
            },
        ];
        let detected = Detected {
            swings,
            ..Detected::default()
        };
        let pts = target_major_trend(&bars, &detected, 0.001, 0.0001, true);
        assert_eq!(
            pts,
            vec![(2.0, 1.3000), (5.0, 1.2980), (8.0, 1.2960)],
            "unexpected major trend: {pts:?}"
        );
    }

    #[test]
    fn target_atr_matches_average_true_range() {
        let bars: Vec<Bar> = (0..5i64)
            .map(|i| bar(i * 3600, 1.0, 1.002, 0.998, 1.0))
            .collect();
        let atr = target_atr(&bars, 4);
        assert!((atr - 0.004).abs() < 1e-9, "atr {atr} != 0.004");
    }
}
