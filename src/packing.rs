//! Assets for Bubble Wrap mode: cardboard, bubble wrap, packing and duct
//! tape, packing peanuts, a barcode and a FRAGILE stamp.
//!
//! Everything is drawn here with cairo (original art, nothing copied) and
//! written as PNGs to the cache directory, where data/bubblewrap.css points
//! at them. Drawing is deterministic, so the files only change when the art
//! does.

use gtk::{cairo, gdk, glib};
use std::f64::consts::{PI, TAU};
use std::path::{Path, PathBuf};

/// Where the generated art lives; also substituted into bubblewrap.css.
pub fn texture_dir() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("bubblewrap")
}

pub(crate) type Paint = fn(&cairo::Context, i32, i32);

/// (file name, width, height, painter).
pub(crate) type Art = (&'static str, i32, i32, Paint);

const ART: &[Art] = &[
    ("cardboard", 192, 192, cardboard),
    ("fibers", 128, 128, fibers),
    ("bubbles", BUBBLE_W, BUBBLE_H, bubbles),
    ("bulge", 264, 264, bulge),
    ("bulge-row", STRIP_W, (STRIP_H * HIDPI) as i32, bulge_row),
    ("packing-tape", 64, 22, packing_tape),
    ("packing-tape-v", 26, 64, packing_tape_v),
    ("duct-tape", 64, 64, duct_tape),
    ("peanuts", 420, 64, peanuts),
    ("barcode", 166, 30, barcode),
    ("fragile", 132, 50, fragile),
];

/// Bump this whenever a painter changes. Drawing everything takes over a
/// tenth of a second (the bulges are most of it), so a released build only
/// redraws the cache when a file is missing or other art drew it.
const ART_REV: u32 = 2;

/// Make sure every texture is in the cache (called once per start).
pub fn write_textures() {
    write_art(&texture_dir(), ART, ART_REV);
}

/// Draw a mode's art into `dir`, unless the cache already holds it.
pub(crate) fn write_art(dir: &Path, art: &[Art], rev: u32) {
    use crate::blocks::write_if_changed;
    let file = |name: &str| dir.join(format!("{name}.png"));
    let stamp_file = dir.join("stamp");
    let stamp = format!("{} art {rev}", env!("CARGO_PKG_VERSION"));
    let fresh = std::fs::read_to_string(&stamp_file).is_ok_and(|s| s == stamp) && art.iter().all(|(name, ..)| file(name).is_file());
    // A debug build always redraws, so art being worked on shows up.
    if fresh && !cfg!(debug_assertions) {
        return;
    }
    let mut complete = true;
    for (name, w, h, paint) in art {
        complete &= render_png(*w, *h, *paint).is_some_and(|png| write_if_changed(&file(name), &png));
    }
    if complete {
        write_if_changed(&stamp_file, stamp.as_bytes());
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
pub(crate) fn noise(x: i64, y: i64, seed: u32) -> f64 {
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
    let (d, dx, dy, _) = two_nearest_bubbles(x, y);
    (d, dx, dy)
}

/// The same, plus the distance to the second nearest centre: the two are
/// equal on the lines where neighbouring bubbles' cells meet.
fn two_nearest_bubbles(x: f64, y: f64) -> (f64, f64, f64, f64) {
    let row = (y / ROW).round();
    let mut best = (f64::MAX, 0.0, 0.0);
    let mut second = f64::MAX;
    for r in [row - 1.0, row, row + 1.0] {
        let shift = if (r as i64).rem_euclid(2) == 1 { PITCH / 2.0 } else { 0.0 };
        let col = ((x - shift) / PITCH).round();
        for c in [col - 1.0, col, col + 1.0] {
            let (cx, cy) = (c * PITCH + shift, r * ROW);
            let (dx, dy) = (x - cx, y - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d < best.0 {
                second = best.0;
                best = (d, dx, dy);
            } else if d < second {
                second = d;
            }
        }
    }
    (best.0, best.1, best.2, second)
}

/// One point of bubble wrap film lying flat: a clear dome inside a bubble,
/// thin film outside.
fn film(x: f64, y: f64) -> [f64; 4] {
    let radius = RADIUS;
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
        [0.94, 0.97, 1.0, 0.08 + ring * 0.20]
    }
}

/// A seamless tile of plain bubble wrap.
fn bubbles(cr: &cairo::Context, w: i32, h: i32) {
    per_pixel(cr, w, h, film);
}

// ------------------------------------------------- the bulge (selection)
//
// Whatever is selected is wrapped in a sheet that is being pushed out from
// behind. Three things sell that: the middle bubbles swell towards you, the
// film near the anchored edges is pulled long (the bubbles go oval and the
// seams between them open up and whiten in streaks), and the whole sheet is
// lit as one dome, bright on the top left and in shadow on the bottom right.

/// Light from the top left and a little in front (a unit vector).
const LIGHT: [f64; 3] = [-0.42, -0.56, 0.715];
/// Halfway between the light and the viewer, for the glossy highlights.
const HALF_LIGHT: [f64; 3] = [-0.227, -0.302, 0.926];
/// The bulge textures are drawn at twice their on-screen size.
const HIDPI: f64 = 2.0;

/// Straight-alpha "over".
fn over(top: [f64; 4], under: [f64; 4]) -> [f64; 4] {
    let a = top[3] + under[3] * (1.0 - top[3]);
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mix = |i: usize| (top[i] * top[3] + under[i] * under[3] * (1.0 - top[3])) / a;
    [mix(0), mix(1), mix(2), a]
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The integral of `smoothstep(a, b, t)` for t in 0..x (with a >= 0).
fn smoothstep_area(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    (b - a) * (t.powi(3) - t.powi(4) / 2.0) + (x - b).max(0.0)
}

/// How the sheet is stretched from the middle of a bulge (0) to its rim (1):
/// the film's own coordinate advances by `rate` per unit of distance on
/// screen, so a low rate means the film is magnified or pulled long there.
/// It is low in the middle (the bubbles swell towards you), about normal
/// half way out, and lowest at the rim, where the sheet is held down.
struct Pull {
    centre: f64,
    mid: f64,
    rim: f64,
    /// Where `rate` peaks: the film is at its most relaxed here.
    knee: f64,
}

impl Pull {
    fn rate(&self, r: f64) -> f64 {
        self.centre + (self.mid - self.centre) * smoothstep(0.0, self.knee, r) - (self.mid - self.rim) * smoothstep(self.knee, 1.0, r)
    }

    /// The film coordinate at `r`: the integral of `rate`.
    fn at(&self, r: f64) -> f64 {
        self.centre * r + (self.mid - self.centre) * smoothstep_area(0.0, self.knee, r)
            - (self.mid - self.rim) * smoothstep_area(self.knee, 1.0, r)
    }
}

/// Smooth noise along a line that repeats every `period` cells, sharpened
/// into streaks (0..1).
fn streaks(t: f64, period: i64, lane: i64, seed: u32) -> f64 {
    let i = t.floor();
    let f = t - i;
    let cell = |i: i64| noise(i.rem_euclid(period), lane, seed);
    let (a, b) = (cell(i as i64), cell(i as i64 + 1));
    let v = a + (b - a) * f * f * (3.0 - 2.0 * f);
    smoothstep(0.45, 0.85, v)
}

/// One point of film that is being pulled along `dir` (a unit vector) until
/// it is `pull` times longer that way than across. The bubbles keep most of
/// their shape, so it is the seams between them that open up; `streak`
/// (0..1) is how stress-whitened the seam is at this point.
fn pulled_film(x: f64, y: f64, dir: (f64, f64), pull: f64, swell: f64, streak: f64) -> [f64; 4] {
    let (nearest, dx, dy, second) = two_nearest_bubbles(x, y);
    let radius = RADIUS * swell;
    // A bubble is stiffer than the flat film: squeeze it along the pull here
    // so that it comes out oval, not as long as the film around it, once
    // the mapping stretches it.
    let squeeze = pull.powf(0.5);
    let (along, across) = ((dx * dir.0 + dy * dir.1) * squeeze, -dx * dir.1 + dy * dir.0);
    let (u, v) = ((along * dir.0 - across * dir.1) / radius, (along * dir.1 + across * dir.0) / radius);
    let t = (u * u + v * v).sqrt();
    let strain = smoothstep(1.15, 2.4, pull);
    if t < 1.0 {
        // A clear dome: n is its surface normal.
        let n = [u, v, (1.0 - t * t).sqrt()];
        let dot = |l: [f64; 3]| (n[0] * l[0] + n[1] * l[1] + n[2] * l[2]).max(0.0);
        let lambert = dot(LIGHT);
        let gloss = dot(HALF_LIGHT);
        let spot = gloss.powi(90); // the crisp reflection of the light
        let sheen = gloss.powi(10) * 0.30; // and the soft glow around it
        let wall = smoothstep(0.78, 1.0, t).powi(2); // the bubble's wall, seen edge on
        // Light that went in at the top left comes out as a bright crescent
        // just inside the far wall.
        let far = ((u * 0.6 + v * 0.8) / t.max(1e-6)).max(0.0);
        let caustic = far.powi(3) * smoothstep(0.45, 0.80, t) * (1.0 - smoothstep(0.86, 1.0, t)) * 0.34;
        // The side facing away from the light is in shade.
        let shade = (far * t).powf(1.5) * 0.30 * (1.0 - caustic * 2.0).max(0.0);
        let body = [0.93, 0.96, 1.0, 0.07 + lambert * 0.09 + strain * 0.05];
        let shaded = over([0.20, 0.13, 0.08, shade], body);
        let light = (spot * 0.95 + sheen + wall * 0.42 + caustic).min(0.96);
        over([1.0, 1.0, 1.0, light], shaded)
    } else {
        // The flat seam. The seal ring at the bubble's foot, the bubble's
        // shadow on the film below and to the right of it, and the milky
        // streaks of plastic that has been stretched too far.
        let out = (t - 1.0) * radius;
        let ring = (1.0 - out / 1.5).clamp(0.0, 1.0);
        let cast = ((u * 0.6 + v * 0.8) / t).max(0.0).powi(2) * (1.0 - out / 3.2).clamp(0.0, 1.0) * 0.30;
        let milky = strain * (0.10 + 0.55 * streak);
        // The weld between one bubble's cell and the next: a faint web that
        // shows how far the sheet has been dragged.
        let weld = (1.0 - (second - nearest) / 1.1).clamp(0.0, 1.0) * (0.16 + strain * 0.30);
        let seam = [0.95, 0.97, 1.0, (0.07 + ring * 0.24 + milky + weld).min(0.85)];
        over(seam, [0.20, 0.13, 0.08, cast * (1.0 - strain * 0.6)])
    }
}

/// Light the whole sheet as one dome whose surface leans outward by `slope`
/// (rise over run) along `out`, a unit vector: a soft highlight where it
/// faces the light, a glossy glare (both scaled by `shine`), and shade
/// where it turns away.
fn dome_light(film: [f64; 4], out: (f64, f64), slope: f64, shine: f64) -> [f64; 4] {
    let len = (slope * slope + 1.0).sqrt();
    let n = [out.0 * slope / len, out.1 * slope / len, 1.0 / len];
    let dot = |l: [f64; 3]| n[0] * l[0] + n[1] * l[1] + n[2] * l[2];
    let lit = dot(LIGHT) - LIGHT[2];
    let glare = dot(HALF_LIGHT).max(0.0).powi(18);
    let mut c = film;
    if lit < 0.0 {
        c = over([0.16, 0.09, 0.04, (-lit * 0.62).min(0.58)], c);
    } else {
        c = over([1.0, 1.0, 1.0, (lit * 1.7 * shine).min(0.45)], c);
    }
    over([1.0, 1.0, 1.0, glare * 0.62 * shine], c)
}

/// Like `per_pixel`, but averages 2x2 samples: the stretched film is full
/// of thin streaks that would otherwise shimmer.
fn per_pixel_smooth(cr: &cairo::Context, w: i32, h: i32, f: impl Fn(f64, f64) -> [f64; 4]) {
    per_pixel(cr, w, h, |x, y| {
        let mut sum = [0.0; 4];
        for (ox, oy) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
            let [r, g, b, a] = f(x + ox, y + oy);
            sum = [sum[0] + r * a, sum[1] + g * a, sum[2] + b * a, sum[3] + a];
        }
        if sum[3] <= 0.0 {
            return [0.0; 4];
        }
        [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], sum[3] / 4.0]
    });
}

/// The sheet over a selected tile, shown at 100% of it: a square pillow.
fn bulge(cr: &cairo::Context, w: i32, h: i32) {
    const PULL: Pull = Pull { centre: 0.50, mid: 0.86, rim: 0.16, knee: 0.45 };
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    // Half a tile on screen, in the film's own pixels.
    let half = cx / HIDPI;
    per_pixel_smooth(cr, w, h, |x, y| {
        let (px, py) = ((x - cx) / cx, (y - cy) / cy);
        // A rounded-square "radius", so the corners stretch as much as the sides.
        let r = (px.powi(6) + py.powi(6)).powf(1.0 / 6.0).min(1.0);
        let len = (px * px + py * py).sqrt().max(1e-9);
        let dir = (px / len, py / len);
        // Follow the ray from the middle out to this point through the film.
        let (rate, k) = (PULL.rate(r), if r > 1e-6 { PULL.at(r) / r } else { PULL.centre });
        let (sx, sy) = (px * k * half, py * k * half);
        let pull = (k / rate).max(1.0);
        // Stretch marks run along the pull, in broken streaks.
        let turn = py.atan2(px) / TAU;
        let lane = (r * 4.0 + noise(((turn * 96.0).floor() as i64).rem_euclid(96), 3, 31) * 4.0).floor() as i64;
        let streak = streaks(turn * 330.0, 330, lane, 31) * 0.7 + streaks(turn * 90.0, 90, 0, 32) * 0.5;
        let swell = 1.0 + 0.17 * (1.0 - r * r); // the middle bubbles are inflated
        let c = pulled_film(sx, sy, dir, pull, swell, streak.min(1.0));
        // The dome gets steeper towards the rim, then tucks under.
        let grad = (px.powi(5), py.powi(5));
        let glen = (grad.0 * grad.0 + grad.1 * grad.1).sqrt().max(1e-9);
        let slope = 1.9 * r.powf(1.6) + 2.5 * smoothstep(0.90, 1.0, r);
        let c = dome_light(c, (grad.0 / glen, grad.1 / glen), slope, 0.85);
        // Where the sheet is held down: a tight dark crease.
        over([0.12, 0.06, 0.02, smoothstep(0.93, 1.0, r) * 0.38], c)
    });
}

/// On-screen height of the strip the row bulge is drawn for.
const STRIP_H: f64 = 48.0;
/// Its end caps are half as wide as it is tall; the middle repeats.
const STRIP_CAP: f64 = 24.0;
/// The middle is two bubbles long, so it repeats.
const STRIP_MID: f64 = 44.0;
const STRIP_W: i32 = ((STRIP_CAP * 2.0 + STRIP_MID) * HIDPI) as i32;

/// The same sheet over anything long and low (a details row, the side
/// pane's current place, a pressed button): a cushion with one row of fat
/// bubbles along the middle, pulled long towards the top and bottom edges
/// and round the two ends. It is a border-image: the caps keep their shape
/// and the middle repeats, whatever the width.
fn bulge_row(cr: &cairo::Context, w: i32, h: i32) {
    const PULL: Pull = Pull { centre: 0.74, mid: 0.90, rim: 0.24, knee: 0.5 };
    const CORNER: f64 = 13.0;
    let half = STRIP_H / 2.0;
    let rate_x = PITCH * 2.0 / STRIP_MID; // the middle: two bubbles per repeat
    per_pixel_smooth(cr, w, h, |x, y| {
        let (x, y) = (x / HIDPI, y / HIDPI);
        let width = w as f64 / HIDPI;
        // Outside the cushion's rounded outline there is no film at all.
        let (qx, qy) = ((x - width / 2.0).abs() - (width / 2.0 - CORNER), (y - half).abs() - (half - CORNER));
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - CORNER;
        if outside > 0.0 {
            return [0.0; 4];
        }
        let edge = smoothstep(0.0, 3.0, -outside); // 0 at the outline, 1 inside
        // Up and down: swollen in the middle, pulled long at the edges.
        let v = (y - half) / half;
        let ry = v.abs().min(1.0);
        let sy = v.signum() * PULL.at(ry) * half;
        let rate_y = PULL.rate(ry);
        // Sideways: plain along the middle, pulled long round each end.
        let (side, ex) = if x < STRIP_CAP {
            (-1.0, (STRIP_CAP - x) / STRIP_CAP)
        } else if x > width - STRIP_CAP {
            (1.0, (x - (width - STRIP_CAP)) / STRIP_CAP)
        } else {
            (0.0, 0.0)
        };
        let cap_rate = rate_x * (1.0 - 0.72 * smoothstep(0.0, 1.0, ex));
        let into_cap = rate_x * (ex - 0.72 * smoothstep_area(0.0, 1.0, ex)) * STRIP_CAP;
        let sx = if side < 0.0 { -into_cap } else { (x.min(width - STRIP_CAP) - STRIP_CAP) * rate_x + into_cap };
        let (dir, pull) = if cap_rate / rate_y >= 1.0 { ((0.0, 1.0), cap_rate / rate_y) } else { ((1.0, 0.0), rate_y / cap_rate) };
        let streak = if dir.1 > 0.0 {
            // 32 marks to each repeat of the middle, so the pattern repeats with it.
            let mark = (x - STRIP_CAP) / STRIP_MID * 32.0;
            let lane = (ry * 3.0 + noise(((mark / 4.0).floor() as i64).rem_euclid(8), 3, 41) * 3.0).floor() as i64;
            streaks(mark, 32, lane, 41)
        } else {
            let lane = (ex * 3.0 + noise((y / 5.0).floor() as i64, 3, 42) * 3.0).floor() as i64;
            streaks(y / 1.3, 1 << 20, lane, 42)
        };
        let swell = 1.0 + 0.16 * (1.0 - ry * ry) * (1.0 - ex * ex);
        let c = pulled_film(sx, sy, dir, pull, swell, streak * edge);
        // The cushion's height is profile(across) * profile(along); its
        // surface leans outward along the downhill direction.
        let profile = |t: f64| 1.0 - (1.0 - t).powf(2.2);
        let lean = |t: f64| 2.2 * (1.0 - t).powf(1.2);
        let (ax, ay) = (1.0 - ex, 1.0 - ry);
        let (gx, gy) = (side * lean(ax) * profile(ay), v.signum() * profile(ax) * lean(ay));
        let glen = (gx * gx + gy * gy).sqrt();
        // (Less shine than a tile gets: there is text all along a row.)
        let out = if glen > 1e-9 { (gx / glen, gy / glen) } else { (0.0, 1.0) };
        let c = dome_light(c, out, glen * 0.85, 0.55);
        let c = over([0.12, 0.06, 0.02, (1.0 - edge) * 0.40], c);
        [c[0], c[1], c[2], c[3] * smoothstep(0.0, 0.8, -outside)]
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

    /// The film must not tear: its coordinate is the running total of the
    /// rate it is pulled at, all the way from the middle to the rim.
    #[test]
    fn pull_adds_up() {
        let pull = Pull { centre: 0.5, mid: 0.86, rim: 0.16, knee: 0.45 };
        let (steps, mut sum) = (2000, 0.0);
        for i in 0..steps {
            sum += pull.rate((i as f64 + 0.5) / steps as f64) / steps as f64;
            let r = (i + 1) as f64 / steps as f64;
            assert!((pull.at(r) - sum).abs() < 1e-4, "at {r}: {} vs {sum}", pull.at(r));
        }
    }

    /// bubblewrap.css cuts bulge-row.png into its two caps and its two
    /// halves by pixel count.
    #[test]
    fn strip_matches_its_border_image_slices() {
        let css = include_str!("../data/bubblewrap.css");
        assert_eq!((STRIP_CAP * HIDPI, STRIP_H * HIDPI / 2.0), (48.0, 48.0));
        assert!(css.contains("border-image-slice: 48;"));
    }

    /// The middle of the strip repeats: its two ends show the same film.
    #[test]
    fn strip_middle_repeats() {
        let h = (STRIP_H * HIDPI) as i32;
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, STRIP_W, h).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            bulge_row(&cr, STRIP_W, h);
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let (left, right) = ((STRIP_CAP * HIDPI) as usize, ((STRIP_CAP + STRIP_MID) * HIDPI) as usize);
        for y in 0..h as usize {
            for c in 0..4 {
                let (a, b) = (data[y * stride + left * 4 + c], data[y * stride + right * 4 + c]);
                assert!(a.abs_diff(b) <= 2, "row {y}: {a} vs {b}");
            }
        }
    }
}
