//! Rasteriser: supersampled RGB canvas -> downsampled PNG (pure Rust).

use std::io::Write;

use crate::font_data::{GLYPHS_BOLD, GLYPHS_REGULAR, GLYPH_ADVANCE, GLYPH_H, GLYPH_W};
use crate::{Annotation, ChartError, ChartPoint, Detected, LineStyle, Result, ChartSpec, Bar};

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
        text.chars().count() as f64 * GLYPH_ADVANCE as f64 * scale as f64 / SS as f64
    }

    /// Draw text with top-left at final (x, y) adjusted by `align`.
    /// Returns drawn width (final px). Glyphs outside ASCII render as '?'.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f64, y: f64, text: &str, scale: i32, c: [u8; 3], bold: bool, align: Align) {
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

    /// Text on a filled chip; the chip is clamped inside the canvas so
    /// labels are never clipped. Returns chip width in final px.
    fn chip_text(&mut self, x: f64, y: f64, text: &str, scale: i32, fg: [u8; 3], align: Align) -> f64 {
        let tw = Self::text_width_final(text, scale);
        let th = GLYPH_H as f64 * scale as f64 / SS as f64;
        let pad = 4.0;
        let mut cx0 = match align {
            Align::Left => x,
            Align::Center => x - (tw + pad * 2.0) / 2.0,
            Align::Right => x - tw - pad * 2.0,
        };
        let max_x = self.w as f64 / SS as f64 - 2.0;
        if cx0 + tw + pad * 2.0 > max_x {
            cx0 = (max_x - tw - pad * 2.0).max(1.0);
        }
        if cx0 < 1.0 {
            cx0 = 1.0;
        }
        let cy0 = y.max(1.0);
        self.fill(cx0, cy0, cx0 + tw + pad * 2.0, cy0 + th + 4.0, CHIP_BG);
        // left accent bar
        self.fill(cx0, cy0, cx0 + 2.0, cy0 + th + 4.0, fg);
        self.text(cx0 + pad + 2.0, cy0 + 2.0, text, scale, fg, false, Align::Left);
        tw + pad * 2.0 + 2.0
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

fn decimals_for(symbol: &str, price: f64) -> usize {
    let s = symbol.to_ascii_uppercase();
    if s.contains("JPY") {
        3
    } else if price.abs() >= 100.0 {
        2
    } else if price.abs() >= 1.0 {
        5
    } else {
        6
    }
}

fn fmt_price(symbol: &str, price: f64) -> String {
    format!("{:.*}", decimals_for(symbol, price), price)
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

pub fn draw(spec: &ChartSpec, bars: &[Bar], detected: &Detected) -> Result<Vec<u8>> {
    let width = spec.width.unwrap_or(crate::DEFAULT_WIDTH).clamp(400, 2400);
    let height = spec.height.unwrap_or(crate::DEFAULT_HEIGHT).clamp(300, 1600);
    let (fw, fh) = (width as i32, height as i32);
    let mut canvas = Canvas::new(fw * SS, fh * SS, BG);

    let axis_right = spec.price_axis_right;
    let (margin_left, margin_right) = if axis_right { (14.0, 94.0) } else { (94.0, 14.0) };
    let title_h = 36.0;
    let bottom = 28.0;
    let x0 = margin_left;
    let x1 = fw as f64 - margin_right;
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
    if detected.bos.is_some() || spec.auto.enabled() {
        // BOS level is a bar extreme already; no expansion needed.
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

    // Plot background + border.
    canvas.fill(x0, y0, x1, y1, PLOT_BG);

    // Title.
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
    if spec.auto.enabled() {
        let mut bits: Vec<String> = Vec::new();
        if let Some(bos) = &detected.bos {
            bits.push(format!("BOS {}", bos.direction));
        }
        if let Some(trend) = &detected.trend {
            bits.push(format!("trend {}", trend.direction));
        }
        if !bits.is_empty() {
            canvas.text(
                x1 - 6.0,
                10.0,
                &bits.join("  ·  ").replace('·', "-"),
                1,
                MUTED,
                false,
                Align::Right,
            );
        }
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
                let zx0 = from_time.map(|t| layout.x_for_time(t)).unwrap_or(x0);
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
                let tx0 = time.map(|t| layout.x_for_time(t)).unwrap_or(x0);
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

    // ---- grid ----
    let step = nice_step(p_hi - p_lo, 6.0);
    let mut tick = (p_lo / step).ceil() * step;
    while tick <= p_hi {
        let ty = layout.y_for_price(tick);
        if ty > y0 && ty < y1 {
            canvas.line(x0, ty, x1, ty, GRID, 1.0, LineStyle::Solid);
            let label = fmt_price(&spec.symbol, tick);
            if axis_right {
                canvas.text(x1 + 6.0, ty - 7.0, &label, 1, MUTED, false, Align::Left);
            } else {
                canvas.text(x0 - 6.0, ty - 7.0, &label, 1, MUTED, false, Align::Right);
            }
        }
        tick += step;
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

    // ---- annotations ----
    let mut trade_labels: Vec<(f64, String, [u8; 3])> = Vec::new();
    for annotation in &spec.annotations {
        match annotation {
            Annotation::Trendline {
                points,
                extend,
                color,
                label,
            } => {
                let c = col(color, [167, 139, 250]);
                let (mut ax, mut ay) = point_px(&layout, &points[0]);
                let (mut bx, mut by) = point_px(&layout, &points[1]);
                if *extend && bx > ax {
                    // extend ray to the right plot edge
                    let slope = (by - ay) / (bx - ax);
                    by = ay + slope * (x1 - ax);
                    bx = x1;
                    let _ = (&mut ax, &mut ay);
                }
                if let Some((sx0, sy0, sx1, sy1)) = clip_segment(ax, ay, bx, by, x0, y0, x1, y1) {
                    canvas.line(sx0, sy0, sx1, sy1, c, 1.6, LineStyle::Solid);
                    for (px, py) in [(sx0, sy0), (sx1, sy1)] {
                        canvas.disc(px, py, 2.2, c);
                    }
                    if let Some(text) = label {
                        canvas.chip_text(
                            sx1 - 4.0,
                            (sy1 - 22.0).clamp(y0 + 2.0, y1 - 20.0),
                            text,
                            1,
                            c,
                            Align::Right,
                        );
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
                axis_label(&mut canvas, &layout, axis_right, hy, &text, c, 1);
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
                let zx0 = from_time.map(|t| layout.x_for_time(t)).unwrap_or(x0);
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
                    canvas.chip_text(
                        zx0 + 6.0,
                        (zy_top + 4.0).clamp(y0 + 2.0, y1 - 20.0),
                        text,
                        1,
                        c,
                        Align::Left,
                    );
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
                let above = my - 20.0 >= y0;
                let ty = if above { my - 20.0 } else { my + 6.0 };
                let tw = Canvas::text_width_final(text, 1);
                let tx = (mx - tw / 2.0).clamp(x0 + 2.0, (x1 - tw - 2.0).max(x0 + 2.0));
                canvas.fill(tx - 3.0, ty - 2.0, tx + tw + 3.0, ty + 15.0, CHIP_BG);
                canvas.text(tx, ty, text, 1, c, true, Align::Left);
            }
            Annotation::Trade {
                side,
                entry,
                stop_loss,
                take_profit,
                time,
                label,
            } => {
                let tx0 = time.map(|t| layout.x_for_time(t)).unwrap_or(x0).clamp(x0, x1);
                let entry_c = [96, 165, 250];
                let ey = layout.y_for_price(*entry);
                let sy = layout.y_for_price(*stop_loss);
                let ty = layout.y_for_price(*take_profit);
                canvas.line(tx0, ey, x1, ey, entry_c, 1.4, LineStyle::Solid);
                canvas.line(tx0, sy, x1, sy, DOWN, 1.4, LineStyle::Dashed);
                canvas.line(tx0, ty, x1, ty, UP, 1.4, LineStyle::Dashed);
                let rr = crate::reward_risk(*entry, *stop_loss, *take_profit);
                let prefix = label
                    .as_ref()
                    .map(|l| format!("{l} "))
                    .unwrap_or_default();
                trade_labels.push((
                    ey,
                    format!("{prefix}Entry {}", fmt_price(&spec.symbol, *entry)),
                    entry_c,
                ));
                trade_labels.push((
                    sy,
                    format!("SL {}", fmt_price(&spec.symbol, *stop_loss)),
                    DOWN,
                ));
                trade_labels.push((
                    ty,
                    format!(
                        "TP {}  1:{rr:.2}R",
                        fmt_price(&spec.symbol, *take_profit)
                    ),
                    UP,
                ));
                let _ = side;
            }
        }
    }

    // Trade labels: right-aligned chips inside the plot, de-overlapped.
    trade_labels.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut last_y = f64::NEG_INFINITY;
    for (mut ly, text, c) in trade_labels {
        if ly < last_y + 16.0 {
            ly = last_y + 16.0;
        }
        if ly > y1 - 18.0 {
            ly = y1 - 18.0;
        }
        last_y = ly;
        canvas.chip_text(x1 - 6.0, ly - 8.0, &text, 1, c, Align::Right);
    }

    // ---- auto overlays ----
    if spec.auto.enabled() {
        let high_c = [251, 191, 36];
        let low_c = [56, 189, 248];
        for swing in &detected.swings {
            let sx = layout.x_for_time(swing.time).clamp(x0, x1);
            let sy = layout.y_for_price(swing.price).clamp(y0, y1);
            let c = if swing.kind == "high" { high_c } else { low_c };
            canvas.disc(sx, sy, 2.4, c);
            if swing.kind == "high" {
                canvas.line(sx - 3.5, sy - 4.0, sx, sy - 8.0, c, 1.4, LineStyle::Solid);
                canvas.line(sx, sy - 8.0, sx + 3.5, sy - 4.0, c, 1.4, LineStyle::Solid);
                let ly = (sy - 24.0).max(y0 + 2.0);
                canvas.text(sx, ly, &swing.label, 1, c, true, Align::Center);
            } else {
                canvas.line(sx - 3.5, sy + 4.0, sx, sy + 8.0, c, 1.4, LineStyle::Solid);
                canvas.line(sx, sy + 8.0, sx + 3.5, sy + 4.0, c, 1.4, LineStyle::Solid);
                let ly = (sy + 10.0).min(y1 - 16.0);
                canvas.text(sx, ly, &swing.label, 1, c, true, Align::Center);
            }
        }
        if let Some(bos) = &detected.bos {
            let c = [251, 146, 60];
            let bx0 = layout.x_for_time(bos.swing_time);
            let bx1 = layout.x_for_time(bos.time);
            let by = layout.y_for_price(bos.swing_price);
            if by >= y0 && by <= y1 {
                let ext = x1.min(bx1 + (x1 - x0) * 0.04);
                canvas.line(bx0.max(x0), by, ext.max(bx1), by, c, 1.5, LineStyle::Dashed);
                let ly = if bos.direction == "down" {
                    (by + 6.0).min(y1 - 18.0)
                } else {
                    (by - 24.0).max(y0 + 2.0)
                };
                canvas.chip_text(bx1 + 4.0, ly, "BOS", 1, c, Align::Left);
            }
        }
        if let Some(trend) = &detected.trend {
            if trend.points.len() >= 2 {
                let c = [167, 139, 250];
                let first = &trend.points[0];
                let last = &trend.points[trend.points.len() - 1];
                let (ax, ay) = point_px(&layout, first);
                let (bx, by) = point_px(&layout, last);
                let (ex, ey) = if bx > ax && (bx - ax).abs() > f64::EPSILON {
                    let slope = (by - ay) / (bx - ax);
                    (x1, ay + slope * (x1 - ax))
                } else {
                    (bx, by)
                };
                if let Some((sx0, sy0, sx1, sy1)) = clip_segment(ax, ay, ex, ey, x0, y0, x1, y1) {
                    canvas.line(sx0, sy0, sx1, sy1, c, 1.6, LineStyle::Solid);
                    canvas.chip_text(
                        sx1 - 4.0,
                        (sy1 - 22.0).clamp(y0 + 2.0, y1 - 20.0),
                        "Trend",
                        1,
                        c,
                        Align::Right,
                    );
                }
            }
        }
    }

    let rows = canvas.to_rgb_rows();
    encode_png(&rows, width, height)
}

/// Hline label: chip in the price-axis margin when it fits, else a chip
/// inside the plot at the right edge (never clipped).
fn axis_label(
    canvas: &mut Canvas,
    layout: &Layout,
    axis_right: bool,
    y: f64,
    text: &str,
    color: [u8; 3],
    scale: i32,
) {
    let chip_y = (y - 8.0).clamp(layout.y0 + 1.0, layout.y1 - 17.0);
    if axis_right {
        let avail = canvas.w as f64 / SS as f64 - layout.x1 - 10.0;
        if Canvas::text_width_final(text, scale) <= avail {
            canvas.chip_text(layout.x1 + 4.0, chip_y, text, scale, color, Align::Left);
            return;
        }
    } else {
        let avail = layout.x0 - 10.0;
        if Canvas::text_width_final(text, scale) <= avail {
            canvas.chip_text(layout.x0 - 4.0, chip_y, text, scale, color, Align::Right);
            return;
        }
    }
    canvas.chip_text(layout.x1 - 6.0, chip_y, text, scale, color, Align::Right);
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
