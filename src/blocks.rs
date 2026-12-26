//! Assets for Blocks mode: the bundled pixel font and the voxel textures.
//!
//! The textures are drawn here from a seeded noise function (original art,
//! nothing copied) and written as small PNGs to the cache directory, where
//! data/blocks.css points at them. Each texture is a grid of 4px voxels so it
//! stays crisp without any scaling.

use gtk::{gdk_pixbuf, glib};
use std::path::{Path, PathBuf};

const FONT: &[u8] = include_bytes!("../data/fonts/PixelifySans.ttf");
pub const FONT_FAMILY: &str = "Pixelify Sans";

/// Size of one voxel in pixels.
const VOXEL: usize = 4;
/// Textures are VOXELS x VOXELS voxels and tile seamlessly.
const VOXELS: usize = 16;

/// Where the generated textures live; also substituted into blocks.css.
pub fn texture_dir() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("blocks")
}

pub fn register_font() {
    register("PixelifySans.ttf", FONT);
}

/// Make a bundled font available to this process only (nothing is
/// installed system-wide). Must run before GTK lays out any text.
pub(crate) fn register(file: &str, font: &[u8]) {
    let path = glib::user_cache_dir().join("rusty").join("fonts").join(file);
    if !write_if_changed(&path, font) {
        return;
    }
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return };
    // SAFETY: a null config means "the current config"; the path is a valid
    // NUL-terminated string that outlives the call.
    unsafe {
        FcConfigAppFontAddFile(std::ptr::null_mut(), c_path.as_ptr().cast());
    }
}

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const u8) -> i32;
}

/// Write `bytes` to `path` unless it already holds them. False on failure.
pub(crate) fn write_if_changed(path: &Path, bytes: &[u8]) -> bool {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return true;
    }
    path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(path, bytes).is_ok()
}

/// Generate the textures used by blocks.css (cheap; done once per start).
pub fn write_textures() {
    let dir = texture_dir();
    for (name, draw) in TEXTURES {
        let px = render(*draw);
        let pb = gdk_pixbuf::Pixbuf::from_bytes(
            &glib::Bytes::from_owned(px),
            gdk_pixbuf::Colorspace::Rgb,
            true,
            8,
            SIZE as i32,
            SIZE as i32,
            (SIZE * 4) as i32,
        );
        if let Ok(png) = pb.save_to_bufferv("png", &[]) {
            write_if_changed(&dir.join(format!("{name}.png")), &png);
        }
    }
}

const SIZE: usize = VOXEL * VOXELS;
type Rgba = [u8; 4];
type Draw = fn(x: usize, y: usize) -> Rgba;

const TEXTURES: &[(&str, Draw)] = &[
    ("speckle", speckle),
    ("turf", turf),
    ("planks", planks),
    ("stone", stone),
    ("bedrock", bedrock),
];

fn render(draw: Draw) -> Vec<u8> {
    let mut out = vec![0u8; SIZE * SIZE * 4];
    for vy in 0..VOXELS {
        for vx in 0..VOXELS {
            let c = draw(vx, vy);
            for py in 0..VOXEL {
                for px in 0..VOXEL {
                    let i = ((vy * VOXEL + py) * SIZE + vx * VOXEL + px) * 4;
                    out[i..i + 4].copy_from_slice(&c);
                }
            }
        }
    }
    out
}

/// Deterministic per-voxel noise in 0..256.
fn noise(x: usize, y: usize, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h & 0xff
}

fn shade(base: [u8; 3], delta: i32) -> Rgba {
    let f = |c: u8| (c as i32 + delta).clamp(0, 255) as u8;
    [f(base[0]), f(base[1]), f(base[2]), 255]
}

/// Translucent light/dark voxels, laid over any tile colour.
fn speckle(x: usize, y: usize) -> Rgba {
    let n = noise(x, y, 1);
    match n {
        0..=40 => [0, 0, 0, 46],
        41..=80 => [0, 0, 0, 22],
        200..=230 => [255, 255, 255, 22],
        231..=255 => [255, 255, 255, 40],
        _ => [0, 0, 0, 0],
    }
}

/// A moss cap with an uneven lower edge; transparent below it.
fn turf(x: usize, y: usize) -> Rgba {
    let depth = 2 + (noise(x, 0, 7) % 3) as usize; // 2..=4 voxels
    if y >= depth {
        return [0, 0, 0, 0];
    }
    let moss = [92, 150, 58];
    shade(moss, (noise(x, y, 8) as i32 - 128) / 6 + if y == 0 { 14 } else { 0 })
}

/// Horizontal timber boards with staggered joints.
fn planks(x: usize, y: usize) -> Rgba {
    let wood = [122, 86, 52];
    let board = y / 4;
    let row = y % 4;
    let joint = (x + board * 5) % 16 == 0;
    if row == 3 || joint {
        return shade(wood, -44);
    }
    let grain = (noise(x, board, 3) as i32 - 128) / 10;
    shade(wood, grain + if row == 0 { 10 } else { 0 })
}

/// Grey cobbles for buttons.
fn stone(x: usize, y: usize) -> Rgba {
    let base = [118, 118, 114];
    let n = noise(x, y, 4) as i32;
    let crack = noise(x / 3, y / 3, 5) < 30 && noise(x, y, 6) < 90;
    shade(base, if crack { -40 } else { (n - 128) / 8 })
}

/// Very dark rock for the window background.
fn bedrock(x: usize, y: usize) -> Rgba {
    let base = [38, 34, 31];
    let n = noise(x, y, 9) as i32;
    shade(base, (n - 128) / 14)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_have_the_right_size() {
        for (_, draw) in TEXTURES {
            assert_eq!(render(*draw).len(), SIZE * SIZE * 4);
        }
    }
}
