//! Assets for Pinball mode: the dot-matrix score font, the flippers, the
//! star on the pop bumpers, the ribs of a lamp's lens and the TILT sign.
//!
//! The art is drawn here with cairo (original, nothing copied) and written
//! as PNGs to the cache directory, where data/pinball.css points at it. Rails,
//! bumpers, bulbs and glows are CSS, so they follow the accent colour.

use crate::packing::{Art, write_art};
use gtk::{cairo, glib};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::path::PathBuf;

/// Pixelify Sans redrawn as round dots by data/fonts/dotmatrix.py.
const FONT: &[u8] = include_bytes!("../data/fonts/RustyDotMatrix.ttf");
pub const FONT_FAMILY: &str = "Rusty Dot Matrix";

/// (file name, width, height, painter), all at twice the size they're shown.
const ART: &[Art] = &[
    ("flippers", 760, 260, flippers),
    ("star", 144, 144, star),
    ("lens", 320, 320, lens),
    ("bulbs", 1280, 28, bulbs),
    ("tilt", 232, 72, tilt),
];

/// Bump this whenever a painter changes.
const ART_REV: u32 = 1;

/// Where the generated art lives; also substituted into pinball.css.
pub fn texture_dir() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("pinball")
}

pub fn write_textures() {
    write_art(&texture_dir(), ART, ART_REV);
}

pub fn register_font() {
    crate::blocks::register("RustyDotMatrix.ttf", FONT);
}

type Rgb = (f64, f64, f64);
const CREAM: Rgb = (1.0, 0.945, 0.816);
const RED: Rgb = (0.831, 0.141, 0.173);
const YELLOW: Rgb = (1.0, 0.765, 0.18);
const INK: Rgb = (0.035, 0.05, 0.14);

fn fill(cr: &cairo::Context, (r, g, b): Rgb, a: f64) {
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.fill();
}

fn circle(cr: &cairo::Context, x: f64, y: f64, r: f64) {
    cr.new_path();
    cr.arc(x, y, r, 0.0, TAU);
}

/// The bottom of the playfield: slingshots, flippers and the ball.
fn flippers(cr: &cairo::Context, w: i32, h: i32) {
    let (w, h) = (w as f64, h as f64);
    for side in [1.0, -1.0] {
        let _ = cr.save();
        cr.translate(w / 2.0, 0.0);
        cr.scale(side, 1.0);
        // Slingshot: a rubber band round three posts, over a plastic.
        let posts = [(-330.0, 14.0), (-330.0, 104.0), (-236.0, 150.0)];
        let band = |cr: &cairo::Context| {
            cr.new_path();
            for (x, y) in posts {
                cr.line_to(x, y);
            }
            cr.close_path();
        };
        cr.set_line_join(cairo::LineJoin::Round);
        band(cr);
        cr.set_line_width(26.0);
        cr.set_source_rgb(CREAM.0, CREAM.1, CREAM.2);
        let _ = cr.stroke_preserve();
        fill(cr, RED, 1.0);
        band(cr);
        cr.set_line_width(4.0);
        cr.set_source_rgb(INK.0, INK.1, INK.2);
        let _ = cr.stroke();
        for (x, y) in posts {
            circle(cr, x, y, 7.0);
            fill(cr, YELLOW, 1.0);
        }
        // Inlane guide: a chrome wire down to the flipper.
        for (width, shade) in [(12.0, 0.30), (8.0, 0.72), (3.0, 0.97)] {
            cr.new_path();
            cr.move_to(-368.0, 20.0);
            cr.line_to(-368.0, 126.0);
            cr.line_to(-216.0, 196.0);
            cr.set_line_width(width);
            cr.set_source_rgb(shade, shade, shade + 0.02);
            let _ = cr.stroke();
        }
        flipper(cr, h);
        let _ = cr.restore();
    }
    ball(cr, w / 2.0 + 118.0, 150.0, 25.0);
}

/// One flipper at rest, hinged at the left and hanging towards the middle.
fn flipper(cr: &cairo::Context, h: f64) {
    let _ = cr.save();
    cr.translate(-196.0, h - 68.0);
    cr.rotate(0.30);
    // A tapered bat: a big round end, a small round end, straight sides.
    let bat = |cr: &cairo::Context, grow: f64| {
        cr.new_path();
        cr.arc(0.0, 0.0, 23.0 + grow, FRAC_PI_2, PI + FRAC_PI_2);
        cr.arc(136.0, 0.0, 12.0 + grow, -FRAC_PI_2, FRAC_PI_2);
        cr.close_path();
    };
    let _ = cr.save();
    cr.translate(3.0, 9.0);
    bat(cr, 4.0);
    fill(cr, INK, 0.55);
    let _ = cr.restore();
    bat(cr, 4.0);
    fill(cr, RED, 1.0);
    bat(cr, -3.0);
    fill(cr, CREAM, 1.0);
    circle(cr, 0.0, 0.0, 11.0);
    fill(cr, RED, 1.0);
    circle(cr, 0.0, 0.0, 5.0);
    fill(cr, YELLOW, 1.0);
    let _ = cr.restore();
}

/// A polished steel ball with a horizon reflected in it.
fn ball(cr: &cairo::Context, x: f64, y: f64, r: f64) {
    circle(cr, x + 4.0, y + 9.0, r);
    fill(cr, INK, 0.5);
    let steel = cairo::RadialGradient::new(x - r * 0.35, y - r * 0.45, r * 0.05, x, y, r);
    for (at, v) in [(0.0, 1.0), (0.25, 0.90), (0.6, 0.58), (0.82, 0.30), (1.0, 0.62)] {
        steel.add_color_stop_rgb(at, v, v, v + 0.03);
    }
    circle(cr, x, y, r);
    let _ = cr.set_source(&steel);
    let _ = cr.fill();
}

/// The printed star on a bumper cap, faint enough to sit under the icon.
fn star(cr: &cairo::Context, w: i32, _h: i32) {
    let c = w as f64 / 2.0;
    cr.new_path();
    for i in 0..16 {
        let r = if i % 2 == 0 { c * 0.98 } else { c * 0.56 };
        let a = i as f64 * TAU / 16.0 - FRAC_PI_2;
        cr.line_to(c + r * a.cos(), c + r * a.sin());
    }
    cr.close_path();
    fill(cr, CREAM, 0.26);
}

/// The ribs moulded into a lamp insert, fading out towards the rim.
fn lens(cr: &cairo::Context, w: i32, _h: i32) {
    let c = w as f64 / 2.0;
    let fade = cairo::RadialGradient::new(c, c, 0.0, c, c, c);
    fade.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.30);
    fade.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.06);
    let _ = cr.set_source(&fade);
    const RIBS: i32 = 36;
    for i in 0..RIBS {
        let a = i as f64 * TAU / RIBS as f64;
        cr.new_path();
        cr.move_to(c, c);
        cr.arc(c, c, c * 1.42, a, a + PI / RIBS as f64);
        cr.close_path();
        let _ = cr.fill();
    }
}

/// A row of marquee bulbs for the sign over the side pane. Longer than the
/// pane is wide: GTK puts a small image tiled with `repeat-x` in the wrong
/// place when it's also resized.
fn bulbs(cr: &cairo::Context, w: i32, h: i32) {
    const STOPS: [(f64, Rgb, f64); 5] =
        [(0.0, (1.0, 1.0, 0.92), 1.0), (0.3, (1.0, 0.88, 0.5), 1.0), (0.45, YELLOW, 0.95), (0.55, YELLOW, 0.35), (1.0, YELLOW, 0.0)];
    let r = h as f64 / 2.0;
    for i in 0..w / 32 {
        let x = i as f64 * 32.0 + 16.0;
        let glow = cairo::RadialGradient::new(x, r, 0.0, x, r, r);
        for (at, (red, green, blue), a) in STOPS {
            glow.add_color_stop_rgba(at, red, green, blue, a);
        }
        circle(cr, x, r, r);
        let _ = cr.set_source(&glow);
        let _ = cr.fill();
    }
}

/// TILT, in lamp-yellow block letters, for error messages.
fn tilt(cr: &cairo::Context, _w: i32, _h: i32) {
    // Each letter as (x, y, width, height) strokes in a 4 x 5 cell.
    const T: &[(f64, f64, f64, f64)] = &[(0.0, 0.0, 4.0, 1.2), (1.4, 0.0, 1.2, 5.0)];
    const I: &[(f64, f64, f64, f64)] = &[(1.4, 0.0, 1.2, 5.0)];
    const L: &[(f64, f64, f64, f64)] = &[(0.4, 0.0, 1.2, 5.0), (0.4, 3.8, 3.4, 1.2)];
    cr.translate(16.0, 8.0);
    cr.transform(cairo::Matrix::new(1.0, -0.06, 0.0, 1.0, 0.0, 12.0));
    for (offset, colour) in [(4.0, INK), (0.0, YELLOW)] {
        for (i, letter) in [T, I, L, T].into_iter().enumerate() {
            cr.new_path();
            for (x, y, w, h) in letter {
                cr.rectangle((i as f64 * 5.0 + x) * 10.0 + offset, y * 10.0 + offset, w * 10.0, h * 10.0);
            }
            fill(cr, colour, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stylesheet_and_art_agree() {
        let css = include_str!("../data/pinball.css");
        let used: Vec<&str> = css.split("@@pin@@/").skip(1).filter_map(|s| s.split_once(".png").map(|(name, _)| name)).collect();
        for name in &used {
            assert!(ART.iter().any(|(n, ..)| n == name), "pinball.css uses {name}.png, which nothing draws");
        }
        for (name, ..) in ART {
            assert!(used.contains(name), "{name}.png is drawn but not used");
        }
    }
}
