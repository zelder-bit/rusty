//! Assets for Aero mode: the window background.
//!
//! The painting is Ben's own artwork from Aqua Fetch
//! (github.com/zelder-bit/aqua-fetch, MIT). It is built into the binary and
//! written once to the cache directory, where data/aero.css points at it.

use gtk::glib;
use std::path::PathBuf;

const BACKGROUND: &[u8] = include_bytes!("../data/aero/background.jpg");

/// Where the background is written; also substituted into aero.css.
pub fn background_path() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("aero").join("background.jpg")
}

/// Put the background where aero.css expects it (cheap; skipped when current).
pub fn write_background() {
    crate::blocks::write_if_changed(&background_path(), BACKGROUND);
}
