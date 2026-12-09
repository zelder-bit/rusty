//! Assets for Bubble Wrap mode: cardboard, bubble wrap, packing and duct
//! tape, packing peanuts, a barcode and a FRAGILE stamp.
//!
//! Everything is drawn here with cairo (original art, nothing copied) and
//! written as PNGs to the cache directory, where data/bubblewrap.css points
//! at them. Drawing is deterministic, so the files are only rewritten when
//! the art changes.

use gtk::{cairo, gdk, glib};
use std::f64::consts::{PI, TAU};
use std::path::PathBuf;

/// Where the generated art lives; also substituted into bubblewrap.css.
pub fn texture_dir() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("bubblewrap")
}

type Paint = fn(&cairo::Context, i32, i32);

/// (file name, width, height, painter).
const ART: &[(&str, i32, i32, Paint)] = &[
    ("cardboard", 192, 192, cardboard),
    ("fibers", 128, 128, fibers),
    ("bubbles", BUBBLE_W, BUBBLE_H, bubbles),
    ("bulge", 264, 264, bulge),
    ("bulge-row", 48, 48, bulge_row),
    ("packing-tape", 64, 22, packing_tape),
    ("packing-tape-v", 26, 64, packing_tape_v),
    ("duct-tape", 64, 64, duct_tape),
    ("peanuts", 420, 64, peanuts),
    ("barcode", 166, 30, barcode),
    ("fragile", 132, 50, fragile),
];

/// Draw every texture into the cache (cheap; done once per start).
pub fn write_textures() {
    let dir = texture_dir();
    for (name, w, h, paint) in ART {
        if let Some(png) = render_png(*w, *h, *paint) {
            crate::blocks::write_if_changed(&dir.join(format!("{name}.png")), &png);
        }
    }
}

fn render_png(w: i32, h: i32, paint: Paint) -> Option<Vec<u8>> {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        paint(&cr, w, h);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?.to_vec();
    // Cairo's ARGB32 is premultiplied BGRA in memory on little-endian machines.
    let format = if cfg!(target_endian = "little") {
        gdk::MemoryFormat::B8g8r8a8Premultiplied
    } else {
        gdk::MemoryFormat::A8r8g8b8Premultiplied
    };
    let tex = gdk::MemoryTexture::new(w, h, format, &glib::Bytes::from_owned(data), stride);
    Some(gdk::prelude::TextureExt::save_to_png_bytes(&tex).to_vec())
}

/// Deterministic noise in 0.0..1.0.
fn noise(x: i64, y: i64, seed: u32) -> f64 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xffff) as f64 / 65536.0
}

/// Paint a pixel buffer from a per-pixel function returning straight RGBA (0..1).
fn per_pixel(cr: &cairo::Context, w: i32, h: i32, f: impl Fn(f64, f64) -> [f64; 4]) {
    let Ok(mut img) = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h) else { return };
    let stride = img.stride() as usize;
    if let Ok(mut d) = img.data() {
        for y in 0..h as usize {
            for x in 0..w as usize {
                let [r, g, b, a] = f(x as f64 + 0.5, y as f64 + 0.5);
                let a = a.clamp(0.0, 1.0);
                let px = |c: f64| ((c.clamp(0.0, 1.0) * a) * 255.0).round() as u32;
                let v = (((a * 255.0).round() as u32) << 24) | (px(r) << 16) | (px(g) << 8) | px(b);
                let i = y * stride + x * 4;
                d[i..i + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
    }
    let _ = cr.set_source_surface(&img, 0.0, 0.0);
    let _ = cr.paint();
}

// ---------------------------------------------------------------- cardboard

/// Kraft board: fibrous brown with the faint ridges of the flutes underneath.
fn cardboard(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, |x, y| {
        let flute = (x / 12.0 * TAU).sin() * 0.018; // 12px flutes, tiles in 192
        let grain = (noise(x as i64, (y / 3.0) as i64, 11) - 0.5) * 0.05;
        let fleck = noise(x as i64, y as i64, 12);
        let fleck = if fleck > 0.985 { -0.10 } else if fleck < 0.01 { 0.06 } else { 0.0 };
        let mottle = ((x / 192.0 * TAU).sin() * (y / 192.0 * TAU * 2.0).cos()) * 0.02;
        let d = flute + grain + fleck + mottle;
        [0.769 + d, 0.588 + d, 0.400 + d * 0.8, 1.0]
    });
    // A few long recycled-paper fibres.
    cr.set_line_width(0.7);
    for i in 0..60 {
        let x = noise(i, 0, 13) * w as f64;
        let y = noise(i, 1, 13) * h as f64;
        let a = noise(i, 2, 13) * PI;
        let len = 4.0 + noise(i, 3, 13) * 10.0;
        let dark = noise(i, 4, 13) > 0.4;
        if dark {
            cr.set_source_rgba(0.35, 0.22, 0.10, 0.25);
        } else {
            cr.set_source_rgba(1.0, 0.95, 0.85, 0.22);
        }
        // Draw each fibre at its wrapped copies too, so the tile stays seamless.
        for (ox, oy) in [(0.0, 0.0), (-(w as f64), 0.0), (0.0, -(h as f64)), (-(w as f64), -(h as f64))] {
            cr.move_to(x + ox, y + oy);
            cr.line_to(x + ox + a.cos() * len, y + oy + a.sin() * len);
            let _ = cr.stroke();
        }
    }
}

/// A transparent paper-fibre overlay for coloured tiles and stickers.
fn fibers(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, |x, y| {
        let n = noise(x as i64, (y / 2.0) as i64, 21);
        match n {
            n if n < 0.10 => [0.0, 0.0, 0.0, 0.10],
            n if n < 0.22 => [0.0, 0.0, 0.0, 0.05],
            n if n > 0.92 => [1.0, 1.0, 1.0, 0.10],
            _ => [0.0, 0.0, 0.0, 0.0],
        }
    });
}

// -------------------------------------------------------------- bubble wrap

/// Bubble spacing in px; rows are offset by half a bubble (a hex grid).
const PITCH: f64 = 18.0;
const ROW: f64 = 15.5; // ≈ PITCH * sqrt(3) / 2, rounded so the tile is whole pixels
const RADIUS: f64 = 7.2;
const BUBBLE_W: i32 = 36; // 2 * PITCH: tiles horizontally
const BUBBLE_H: i32 = 31; // 2 * ROW: tiles vertically

/// Distance to the nearest bubble centre on the hex grid, and the offset to it.
fn nearest_bubble(x: f64, y: f64) -> (f64, f64, f64) {
    let row = (y / ROW).round();
    let mut best = (f64::MAX, 0.0, 0.0);
    for r in [row - 1.0, row, row + 1.0] {
        let shift = if (r as i64).rem_euclid(2) == 1 { PITCH / 2.0 } else { 0.0 };
        let col = ((x - shift) / PITCH).round();
        for c in [col - 1.0, col, col + 1.0] {
            let (cx, cy) = (c * PITCH + shift, r * ROW);
            let (dx, dy) = (x - cx, y - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d < best.0 {
                best = (d, dx, dy);
            }
        }
    }
    best
}

/// One point of bubble wrap film: a clear dome inside a bubble, thin film
/// outside. `radius` lets the stretched textures swell the bubbles, and
/// `stress` whitens the film the way over-stretched plastic does.
fn film(x: f64, y: f64, radius: f64, stress: f64) -> [f64; 4] {
    let (d, dx, dy) = nearest_bubble(x, y);
    if d < radius {
        let t = d / radius;
        let nz = (1.0 - t * t).sqrt();
        // Light from the top left: a soft body, a crisp specular spot and a bright rim.
        let (lx, ly) = (-0.5, -0.6);
        let lambert = ((-dx / radius) * lx + (-dy / radius) * ly + nz * 0.62).max(0.0);
        let spec_d = ((dx / radius + 0.38).powi(2) + (dy / radius + 0.42).powi(2)).sqrt();
        let spec = (1.0 - spec_d / 0.26).max(0.0).powf(1.5);
        let rim = ((t - 0.80) / 0.20).clamp(0.0, 1.0).powi(2);
        let shade = ((dx + dy) / radius).max(0.0) * 0.12; // shadow side
        let a = 0.10 + lambert * 0.10 + rim * 0.45 + spec * 0.85 + shade;
        let white = (0.80 + spec * 0.2 + rim * 0.1).min(1.0);
        let tone = if shade > spec { 0.55 } else { white };
        [tone, tone + 0.02, (tone + 0.06).min(1.0), a.min(0.95)]
    } else {
        // The flat seam between bubbles: faint, with a seal ring at the bubble's foot.
        let ring = (1.0 - (d - radius) / 1.6).clamp(0.0, 1.0);
        let a = 0.08 + ring * 0.20 + stress;
        [0.94, 0.97, 1.0, a.min(0.85)]
    }
}

/// A seamless tile of plain bubble wrap.
fn bubbles(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, |x, y| film(x, y, RADIUS, 0.0));
}

/// Wrap that is being pushed out from behind: the middle swells towards you,
/// the bubbles at the edges are pulled long, and the seams between them are
/// stretched white in streaks that radiate outward. Shown at 100% of a
/// selected tile.
fn bulge(cr: &cairo::Context, w: i32, h: i32) {
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let half = cx.min(cy);
    // Source film is drawn larger than the tile wrap so a few big bubbles fill it.
    let zoom = 0.62;
    per_pixel(cr, w, h, |x, y| {
        let (px, py) = ((x - cx) / half, (y - cy) / half);
        // Rounded-square radius, so the corners stretch as much as the sides.
        let r = (px.abs().powi(4) + py.abs().powi(4)).powf(0.25).min(1.0);
        // Map outward with a curve that is flat at both ends: near the centre
        // the film is magnified (the bubbles swell towards you); near the rim
        // the radial scale collapses again, so bubbles and seams are dragged
        // long in the direction they're being stretched.
        let smooth = r * r * (3.0 - 2.0 * r);
        let rs = 0.30 * r + 0.70 * smooth;
        let k = if r > 1e-6 { rs / r } else { 0.30 };
        let (sx, sy) = (px * k * half * zoom + 200.0, py * k * half * zoom + 200.0);
        let swell = 1.0 + 0.18 * (1.0 - r * r); // the middle bubbles are inflated
        // Stress-whitened streaks in the seams, radiating out, strongest at the rim.
        let angle = py.atan2(px);
        let streak = noise((angle * 34.0).floor() as i64, 0, 31);
        let streak = if streak > 0.5 { (streak - 0.5) * 2.0 } else { 0.0 };
        let stress = (r.powi(2) * (0.06 + streak * 0.55)).min(0.6);
        let mut c = film(sx, sy, RADIUS * swell, stress);
        // The rim where the sheet wraps over the edge: a bright roll.
        if r > 0.94 {
            let t = (r - 0.94) / 0.06;
            c = [1.0, 1.0, 1.0, (c[3] + 0.30 * (1.0 - (2.0 * t - 1.0).powi(2))).min(0.9)];
        }
        c
    });
}

/// The same idea for a details-list row: repeats sideways, swells in the
/// middle and stretches long at the top and bottom edges.
fn bulge_row(cr: &cairo::Context, w: i32, h: i32) {
    let cy = h as f64 / 2.0;
    // The film is drawn at 3/4 scale (bigger bubbles); 48px wide is still
    // exactly one horizontal period of the grid, so the strip repeats.
    let zoom = PITCH * 2.0 / w as f64;
    per_pixel(cr, w, h, |x, y| {
        let p = (y - cy) / cy;
        let r = p.abs().min(1.0);
        let smooth = r * r * (3.0 - 2.0 * r);
        let rs = 0.35 * r + 0.65 * smooth;
        let sy = 100.0 + p.signum() * rs * cy * zoom;
        let swell = 1.0 + 0.15 * (1.0 - r * r);
        let streak = noise((x / 3.0) as i64, 0, 41);
        let stress = r.powi(2) * if streak > 0.5 { 0.40 } else { 0.06 };
        film(x * zoom, sy, RADIUS * swell, stress)
    });
}

// ---------------------------------------------------------------- tapes

/// Translucent brown packing tape running sideways: gloss, darker edges and
/// a few wrinkles. It repeats along its length.
fn packing_tape(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, |x, y| {
        let t = y / h as f64;
        let edge = !(0.07..=0.93).contains(&t);
        let gloss = (1.0 - ((t - 0.3) / 0.12).powi(2)).max(0.0) * 0.18;
        let wrinkle = ((x / w as f64 * TAU * 3.0 + t * 2.0).sin() * 0.5 + 0.5) * 0.06;
        let a = if edge { 0.80 } else { 0.62 + wrinkle };
        let base = [0.62 + gloss, 0.42 + gloss, 0.18 + gloss];
        [base[0], base[1], base[2], a]
    });
}

fn packing_tape_v(cr: &cairo::Context, w: i32, h: i32) {
    cr.translate(w as f64, 0.0);
    cr.rotate(PI / 2.0);
    packing_tape(cr, h, w);
}

/// Silver duct tape: a woven scrim under a dull, slightly wrinkled sheen.
fn duct_tape(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, |x, y| {
        let weave = if (x as i64) % 4 == 0 || (y as i64) % 4 == 0 { -0.035 } else { 0.0 };
        let diag = ((x + y) as i64 % 8 == 0) as i32 as f64 * -0.015;
        let crease = ((y / h as f64 * TAU * 2.0 + (x / w as f64 * TAU).sin() * 0.6).sin()) * 0.03;
        let grain = (noise(x as i64, y as i64, 51) - 0.5) * 0.04;
        let v = 0.66 + weave + diag + crease + grain;
        [v, v + 0.01, v + 0.025, 1.0]
    });
}

// ---------------------------------------------------------- packing peanuts

/// A loose drift of S-shaped foam peanuts, for the bottom of panes.
fn peanuts(cr: &cairo::Context, w: i32, h: i32) {
    let n = 22;
    // Place them in two loose layers so the drift looks settled, back ones first.
    let mut spots: Vec<(f64, f64, f64, f64)> = (0..n)
        .map(|i| {
            let x = (i as f64 + noise(i, 0, 61) * 0.8) / n as f64 * w as f64;
            let y = h as f64 - 12.0 - noise(i, 1, 61) * (h as f64 - 30.0) * (0.4 + 0.6 * noise(i, 4, 61));
            let rot = noise(i, 2, 61) * TAU;
            let scale = 0.9 + noise(i, 3, 61) * 0.4;
            (x, y, rot, scale)
        })
        .collect();
    spots.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (x, y, rot, scale) in spots {
        // Draw at the wrapped copies too, so the strip repeats cleanly.
        for ox in [-(w as f64), 0.0, w as f64] {
            peanut(cr, x + ox, y, rot, scale);
        }
    }
}

/// One peanut: a fat S built from two arcs, shaded like extruded foam.
fn peanut(cr: &cairo::Context, x: f64, y: f64, rot: f64, s: f64) {
    let _ = cr.save();
    cr.translate(x, y);
    cr.rotate(rot);
    cr.scale(s, s);
    let s_path = |cr: &cairo::Context| {
        cr.new_path();
        cr.arc(-3.6, 0.0, 4.2, PI, 0.0);
        cr.arc_negative(4.8, 0.0, 4.2, PI, 0.0);
    };
    cr.set_line_cap(cairo::LineCap::Round);
    // Soft shadow
    let _ = cr.save();
    cr.translate(1.2, 1.8);
    s_path(cr);
    cr.set_source_rgba(0.25, 0.15, 0.05, 0.30);
    cr.set_line_width(9.5);
    let _ = cr.stroke();
    let _ = cr.restore();
    // Body: off-white foam
    s_path(cr);
    cr.set_source_rgb(0.93, 0.91, 0.85);
    cr.set_line_width(9.0);
    let _ = cr.stroke_preserve();
    // Darker under-side, then a highlight ridge along the top.
    let _ = cr.save();
    cr.translate(0.6, 0.9);
    cr.set_source_rgba(0.62, 0.58, 0.50, 0.45);
    cr.set_line_width(3.0);
    s_path(cr);
    let _ = cr.stroke();
    let _ = cr.restore();
    let _ = cr.save();
    cr.translate(-0.8, -1.2);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
    cr.set_line_width(2.0);
    s_path(cr);
    let _ = cr.stroke();
    let _ = cr.restore();
    let _ = cr.restore();
}

// ------------------------------------------------------- labels and stamps

/// A shipping-label barcode (random bars, readable by nothing).
fn barcode(cr: &cairo::Context, w: i32, h: i32) {
    let mut x = 2.0;
    let mut i = 0;
    cr.set_source_rgba(0.08, 0.06, 0.05, 0.92);
    while x < w as f64 - 18.0 {
        let bar = 1.0 + (noise(i, 0, 71) * 3.0).floor();
        let gap = 1.0 + (noise(i, 1, 71) * 2.5).floor();
        cr.rectangle(x, 0.0, bar, h as f64);
        x += bar + gap;
        i += 1;
    }
    let _ = cr.fill();
}

/// A red FRAGILE stamp, slightly tilted and unevenly inked.
fn fragile(cr: &cairo::Context, w: i32, h: i32) {
    let (w, h) = (w as f64, h as f64);
    cr.translate(w / 2.0, h / 2.0);
    cr.rotate(-0.10);
    let red = (0.78, 0.13, 0.11);
    cr.set_source_rgba(red.0, red.1, red.2, 0.85);
    cr.set_line_width(2.5);
    cr.rectangle(-w / 2.0 + 8.0, -h / 2.0 + 9.0, w - 16.0, h - 18.0);
    let _ = cr.stroke();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(19.0);
    if let Ok(ext) = cr.text_extents("FRAGILE") {
        // Squeeze to fit inside the box whatever the fallback font.
        let fit = ((w - 30.0) / ext.width()).min(1.0);
        let _ = cr.save();
        cr.scale(fit, 1.0);
        cr.move_to(-ext.width() / 2.0 - ext.x_bearing(), ext.height() / 2.0);
        let _ = cr.show_text("FRAGILE");
        let _ = cr.restore();
    }
    // Knock out specks where the stamp didn't take.
    cr.set_operator(cairo::Operator::DestOut);
    for i in 0..90 {
        let x = (noise(i, 0, 81) - 0.5) * w;
        let y = (noise(i, 1, 81) - 0.5) * h;
        let r = 0.4 + noise(i, 2, 81) * 1.3;
        cr.arc(x, y, r, 0.0, TAU);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.6 + noise(i, 3, 81) * 0.4);
        let _ = cr.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_tile_matches_the_grid() {
        assert_eq!(BUBBLE_W as f64, PITCH * 2.0);
        assert_eq!(BUBBLE_H as f64, ROW * 2.0);
    }
}
