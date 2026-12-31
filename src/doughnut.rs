//! Assets for Doughnut mode: ring and filled doughnuts, the bite taken out of
//! whatever is selected, dripping icing, sprinkles and crumbs.
//!
//! The art is drawn here with cairo (original, nothing copied) and written as
//! PNGs to the cache directory, where data/doughnut.css points at it. The
//! doughnuts and drips are stencils: the icing is left see-through and CSS puts
//! the colour behind it, so it follows the accent and the file type.

use crate::packing::{Art, noise, write_art};
use gtk::{cairo, glib};
use std::f64::consts::{PI, TAU};
use std::path::PathBuf;

/// (file name, width, height, painter), all at twice the size they're shown.
const ART: &[Art] = &[
    ("ring", BOX, BOX, ring),
    ("filled", BOX, BOX, filled),
    ("bite", BOX, BOX, bite),
    ("bite-corner", 120, 120, bite_corner),
    ("drip-dough", DRIP_W * 2 * 15, 96, |cr, w, h| drip(cr, w, h, DOUGH)),
    ("drip-chocolate", DRIP_W * 2 * 2, 96, |cr, w, h| drip(cr, w, h, CHOCOLATE)),
    ("sprinkles", 720, 180, sprinkles),
    ("sprinkles-pile", 440, 180, sprinkles_pile),
    ("crumbs", 400, 200, crumbs),
];

/// Bump this whenever a painter changes.
const ART_REV: u32 = 1;

/// Where the generated art lives; also substituted into doughnut.css.
pub fn texture_dir() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("doughnut")
}

pub fn write_textures() {
    write_art(&texture_dir(), ART, ART_REV);
}

type Rgb = (f64, f64, f64);
// The first three are also in doughnut.css (dn_paper, dn_dough, dn_chocolate).
const PAPER: Rgb = (1.0, 248.0 / 255.0, 234.0 / 255.0);
const DOUGH: Rgb = (241.0 / 255.0, 207.0 / 255.0, 155.0 / 255.0);
const CHOCOLATE: Rgb = (74.0 / 255.0, 38.0 / 255.0, 24.0 / 255.0);
const CRUMB: Rgb = (0.98, 0.87, 0.64);
const CRUST: Rgb = (0.75, 0.47, 0.20);

const SPRINKLES: [Rgb; 6] =
    [(1.0, 1.0, 1.0), (1.0, 0.80, 0.18), (0.20, 0.66, 0.86), (0.36, 0.74, 0.36), (0.93, 0.25, 0.30), (0.55, 0.33, 0.78)];

/// The doughnuts' canvas, and the radii on it.
const BOX: i32 = 208;
const OUTER: f64 = 92.0;
const HOLE: f64 = 35.0;

fn fill(cr: &cairo::Context, (r, g, b): Rgb, a: f64) {
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.fill();
}

fn circle(cr: &cairo::Context, x: f64, y: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x, y, r, 0.0, TAU);
    cr.close_path();
}

/// A closed wavy line round the origin: the edge of poured icing.
fn wavy(cr: &cairo::Context, r: f64, wave: f64, phase: f64) {
    cr.new_sub_path();
    for i in 0..180 {
        let a = i as f64 * TAU / 180.0;
        let r = r + wave * (0.6 * (5.0 * a + phase).sin() + 0.4 * (8.0 * a + phase * 2.3).sin());
        cr.line_to(r * a.cos(), r * a.sin());
    }
    cr.close_path();
}

fn sprinkle(cr: &cairo::Context, x: f64, y: f64, angle: f64, len: f64, colour: Rgb) {
    let _ = cr.save();
    cr.translate(x, y);
    cr.rotate(angle);
    cr.set_line_cap(cairo::LineCap::Round);
    for (off, width, (r, g, b), a) in [(1.5, len * 0.5, (0.2, 0.08, 0.04), 0.30), (0.0, len * 0.46, colour, 1.0)] {
        cr.new_path();
        cr.move_to(-len / 2.0, off);
        cr.line_to(len / 2.0, off);
        cr.set_line_width(width);
        cr.set_source_rgba(r, g, b, a);
        let _ = cr.stroke();
    }
    let _ = cr.restore();
}

/// Dough with an icing-shaped window in it. `hole`: a ring, else a filled one.
fn doughnut(cr: &cairo::Context, hole: bool) {
    let c = BOX as f64 / 2.0;
    cr.translate(c, c);
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    for i in 0..5 {
        circle(cr, 0.0, 5.0, OUTER + 5.0 - i as f64 * 1.5);
        fill(cr, CHOCOLATE, 0.07);
    }
    let icing = |cr: &cairo::Context| {
        cr.new_path();
        wavy(cr, OUTER - 11.0, 5.0, 0.7);
        if hole {
            wavy(cr, HOLE + 9.0, 3.5, 2.1);
        }
    };
    circle(cr, 0.0, 0.0, OUTER);
    let dough = cairo::RadialGradient::new(0.0, 0.0, HOLE, 0.0, 0.0, OUTER);
    for (at, (r, g, b)) in [(0.0, CRUST), (0.25, (0.91, 0.68, 0.38)), (0.86, (0.91, 0.68, 0.38)), (1.0, CRUST)] {
        dough.add_color_stop_rgb(at, r, g, b);
    }
    let _ = cr.set_source(&dough);
    let _ = cr.fill();
    // The icing's shadow on the dough, then the window for its colour.
    icing(cr);
    cr.set_line_width(5.0);
    cr.set_source_rgba(0.35, 0.16, 0.05, 0.35);
    let _ = cr.stroke_preserve();
    cr.set_operator(cairo::Operator::Clear);
    let _ = cr.fill();
    cr.set_operator(cairo::Operator::Over);
    if hole {
        circle(cr, 0.0, 0.0, HOLE);
        fill(cr, PAPER, 1.0);
        cr.new_path();
        cr.arc(0.0, 0.0, HOLE - 1.5, PI * 1.05, PI * 1.75);
        cr.set_line_width(3.0);
        cr.set_source_rgba(0.35, 0.16, 0.05, 0.25);
        let _ = cr.stroke();
    }
    // Gloss: a darker lower edge and a highlight at the top left.
    let _ = cr.save();
    icing(cr);
    cr.clip();
    let shade = cairo::LinearGradient::new(-50.0, -70.0, 50.0, 80.0);
    shade.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.22);
    shade.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.0);
    shade.add_color_stop_rgba(1.0, 0.2, 0.05, 0.05, 0.18);
    let _ = cr.set_source(&shade);
    let _ = cr.paint();
    let _ = cr.restore();
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(5.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.6);
    for (from, to) in [(1.12, 1.36), (1.42, 1.45)] {
        cr.new_path();
        cr.arc(0.0, 0.0, OUTER - 21.0, PI * from, PI * to);
        let _ = cr.stroke();
    }
}

/// Folders: a ring doughnut with sprinkles.
fn ring(cr: &cairo::Context, _w: i32, _h: i32) {
    doughnut(cr, true);
    const COUNT: i64 = 26;
    for i in 0..COUNT {
        let a = (i as f64 + noise(i, 0, 71) * 0.6) * TAU / COUNT as f64;
        let r = [52.0, 70.0, 61.0][i as usize % 3] + noise(i, 1, 71) * 4.0;
        sprinkle(cr, r * a.cos(), r * a.sin(), noise(i, 2, 71) * PI, 8.0, SPRINKLES[i as usize % 6]);
    }
}

/// Files: a filled doughnut with icing piped across it.
fn filled(cr: &cairo::Context, _w: i32, _h: i32) {
    doughnut(cr, false);
    circle(cr, 0.0, 0.0, OUTER - 19.0);
    cr.clip();
    cr.rotate(-0.45);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.new_path();
    for i in 0..9 {
        let y = -76.0 + i as f64 * 19.0;
        cr.line_to(if i % 2 == 0 { -84.0 } else { 84.0 }, y);
    }
    cr.set_line_width(6.0);
    cr.set_source_rgba(1.0, 0.97, 0.90, 0.26);
    let _ = cr.stroke();
}

/// Tooth marks in paper colour, with a rim of soft dough where they cut.
fn bitten(cr: &cairo::Context, marks: &[(f64, f64, f64)]) {
    cr.set_fill_rule(cairo::FillRule::Winding);
    for (grow, colour) in [(8.0, CRUST), (6.0, CRUMB), (0.0, PAPER)] {
        cr.new_path();
        for (x, y, r) in marks {
            circle(cr, *x, *y, r + grow);
        }
        fill(cr, colour, 1.0);
    }
}

/// Laid over a selected doughnut: a bite out of the top right, and its crumbs.
fn bite(cr: &cairo::Context, _w: i32, _h: i32) {
    let c = BOX as f64 / 2.0;
    cr.translate(c, c);
    const MARKS: [(f64, f64, f64); 4] = [(36.0, -80.0, 19.0), (48.0, -54.0, 21.0), (74.0, -32.0, 20.0), (76.0, -76.0, 36.0)];
    // The paper also hides the shadow outside the doughnut; the rim doesn't.
    let _ = cr.save();
    circle(cr, 0.0, 0.0, OUTER);
    cr.clip();
    bitten(cr, &MARKS);
    let _ = cr.restore();
    cr.new_path();
    for (x, y, r) in MARKS {
        circle(cr, x, y, r);
    }
    fill(cr, PAPER, 1.0);
    for (x, y, r) in [(66.0, -66.0, 3.5), (82.0, -54.0, 2.5), (74.0, -82.0, 2.5), (90.0, -72.0, 3.0)] {
        circle(cr, x, y, r);
        fill(cr, CRUST, 0.9);
    }
}

/// The same for a thumbnail, which fills its tile: the top right corner.
fn bite_corner(cr: &cairo::Context, w: i32, _h: i32) {
    let w = w as f64;
    bitten(cr, &[(w - 62.0, 6.0, 22.0), (w - 40.0, 32.0, 24.0), (w - 8.0, 58.0, 22.0), (w, 0.0, 48.0)]);
}

/// One repeat of the drips: (half width, how far down, half the gap after it).
const DRIPS: [(f64, f64, f64); 6] =
    [(14.0, 36.0, 10.0), (9.0, 26.0, 8.0), (17.0, 42.0, 12.0), (11.0, 29.0, 9.0), (13.0, 38.0, 11.0), (8.0, 24.0, 9.0)];
const DRIP_W: i32 = 262; // the widths and gaps above, twice over
const GAP_TOP: f64 = 6.0;

/// The lower edge of the icing. Whatever it runs over is painted here in
/// `under`, and the icing itself is left see-through. The pictures are as long
/// as the widest window: GTK puts a small image tiled with `repeat-x` in the
/// wrong place (see `pinball::bulbs`).
fn drip(cr: &cairo::Context, w: i32, h: i32, under: Rgb) {
    cr.scale(2.0, 2.0);
    let (w, h) = (w / 2, h / 2);
    let drips = || (0..w / DRIP_W).flat_map(|_| DRIPS);
    let edge = |cr: &cairo::Context, down: f64| {
        cr.new_path();
        cr.move_to(0.0, -10.0);
        let mut x = 0.0;
        for (hw, len, gap) in drips() {
            cr.arc_negative(x + hw, len - hw + down, hw, PI, 0.0);
            x += hw * 2.0;
            cr.arc(x + gap, GAP_TOP + gap + down, gap, PI, TAU);
            x += gap * 2.0;
        }
        cr.line_to(w as f64, -10.0);
        cr.close_path();
    };
    cr.rectangle(0.0, 0.0, w as f64, h as f64);
    fill(cr, under, 1.0);
    for down in [4.0, 2.5, 1.0] {
        edge(cr, down);
        fill(cr, (0.25, 0.10, 0.03), 0.14);
    }
    edge(cr, 0.0);
    cr.set_operator(cairo::Operator::Clear);
    let _ = cr.fill();
    cr.set_operator(cairo::Operator::Over);
    // A wet highlight down the left of each drip.
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(2.5);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.6);
    let mut x = 0.0;
    for (hw, len, gap) in drips() {
        cr.new_path();
        cr.arc_negative(x + hw, len - hw, hw - 4.0, PI, PI * 0.72);
        let _ = cr.stroke();
        x += (hw + gap) * 2.0;
    }
}

/// Sprinkles on a grid of jittered cells; `chance` says how full a spot is.
fn scatter(cr: &cairo::Context, w: i32, h: i32, cell: i32, seed: u32, chance: impl Fn(f64, f64) -> f64) {
    for row in 0..i64::from(h / cell) {
        for col in 0..i64::from(w / cell) {
            let at = |n: i64, along: u32| (n as f64 + 0.25 + noise(col, row, seed + along) * 0.5) * f64::from(cell);
            let (x, y) = (at(col, 0), at(row, 1));
            if noise(col, row, seed + 2) < chance(x / f64::from(w), y / f64::from(h)) {
                let colour = SPRINKLES[(noise(col, row, seed + 3) * 6.0) as usize];
                sprinkle(cr, x, y, noise(col, row, seed + 4) * PI, 13.0, colour);
            }
        }
    }
}

/// On the icing, thinning out to the left, where the folder's name is.
fn sprinkles(cr: &cairo::Context, w: i32, h: i32) {
    scatter(cr, w, h, 30, 81, |x, _| x * 0.9);
}

/// The ones that fell to the bottom of the side pane.
fn sprinkles_pile(cr: &cairo::Context, w: i32, h: i32) {
    scatter(cr, w, h, 22, 91, |_, y| y.powi(2) * 1.1);
}

/// All that's left in an empty folder.
fn crumbs(cr: &cairo::Context, w: i32, h: i32) {
    for i in 0..46 {
        let (a, r) = (noise(i, 0, 61) * TAU, noise(i, 1, 61).sqrt());
        let (x, y) = (w as f64 * (0.5 + 0.46 * r * a.cos()), h as f64 * (0.5 + 0.42 * r * a.sin()));
        let size = 2.0 + noise(i, 2, 61).powi(2) * 8.0;
        circle(cr, x, y + size * 0.4, size);
        fill(cr, CHOCOLATE, 0.18);
        circle(cr, x, y, size);
        fill(cr, if i % 3 == 0 { CRUMB } else { CRUST }, 1.0);
        if i % 6 == 0 {
            sprinkle(cr, x + 14.0, y + 9.0, a, 11.0, SPRINKLES[i as usize / 6 % 6]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stylesheet_and_art_agree() {
        let css = include_str!("../data/doughnut.css");
        let used: Vec<&str> = css.split("@@doughnut@@/").skip(1).filter_map(|s| s.split_once(".png").map(|(name, _)| name)).collect();
        for name in &used {
            assert!(ART.iter().any(|(n, ..)| n == name), "doughnut.css uses {name}.png, which nothing draws");
        }
        for (name, ..) in ART {
            assert!(used.contains(name), "{name}.png is drawn but not used");
        }
        // The art is painted to blend into these.
        for (name, (r, g, b)) in [("paper", PAPER), ("dough", DOUGH), ("chocolate", CHOCOLATE)] {
            let hex = |c: f64| (c * 255.0).round() as u8;
            let line = format!("@define-color dn_{name} #{:02x}{:02x}{:02x};", hex(r), hex(g), hex(b));
            assert!(css.contains(&line), "doughnut.css should have {line}");
        }
    }

    #[test]
    fn drips_repeat_at_their_width() {
        let width: f64 = DRIPS.iter().map(|(hw, _, gap)| (hw + gap) * 2.0).sum();
        assert_eq!(width, f64::from(DRIP_W));
    }
}
