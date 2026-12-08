//! Flat, tile-based styling. The CSS template lives in `data/style.css`;
//! `@@name@@` tokens are filled from the palette below at runtime so the
//! accent colour and light/dark mode can change live.

use gtk::{gdk, CssProvider};

const TEMPLATE: &str = include_str!("../data/style.css");
const AERO: &str = include_str!("../data/aero.css");

pub const ACCENTS: &[(&str, &str)] = &[
    ("Cobalt", "#1f6fd1"),
    ("Teal", "#00897b"),
    ("Emerald", "#2e9e4f"),
    ("Lime", "#7cb342"),
    ("Amber", "#f0a30a"),
    ("Ember", "#e2561d"),
    ("Crimson", "#c62845"),
    ("Magenta", "#c2187c"),
    ("Violet", "#6a3fc1"),
    ("Steel", "#546e7a"),
];

struct Palette {
    bg: &'static str,
    fg: &'static str,
    fg_dim: &'static str,
    pane_bg: &'static str,
    surface: &'static str,
    hover: &'static str,
    border: &'static str,
}

const LIGHT: Palette = Palette {
    bg: "#f4f4f4",
    fg: "#1d1d1d",
    fg_dim: "#6b6b6b",
    pane_bg: "#e8e8e8",
    surface: "#ffffff",
    hover: "rgba(0,0,0,0.06)",
    border: "rgba(0,0,0,0.10)",
};

const DARK: Palette = Palette {
    bg: "#1a1a1a",
    fg: "#f2f2f2",
    fg_dim: "#9a9a9a",
    pane_bg: "#111111",
    surface: "#242424",
    hover: "rgba(255,255,255,0.07)",
    border: "rgba(255,255,255,0.10)",
};

/// Follows whatever GTK theme XFCE has selected (via XSettings): these are
/// the standard named colours every GTK theme defines.
const SYSTEM: Palette = Palette {
    bg: "@theme_bg_color",
    fg: "@theme_fg_color",
    fg_dim: "alpha(@theme_fg_color, 0.6)",
    pane_bg: "shade(@theme_bg_color, 0.94)",
    surface: "@theme_base_color",
    hover: "alpha(@theme_fg_color, 0.07)",
    border: "alpha(@theme_fg_color, 0.12)",
};

/// Glossy sky-and-glass mode; data/aero.css layers the gloss on top.
const AERO_PALETTE: Palette = Palette {
    bg: "#eef8ff",
    fg: "#10314a",
    fg_dim: "#4f7591",
    pane_bg: "rgba(255,255,255,0.6)",
    surface: "#ffffff",
    hover: "rgba(80,170,230,0.12)",
    border: "rgba(70,130,180,0.35)",
};

pub const MODES: &[(&str, &str)] = &[("XFCE theme", "system"), ("Light", "light"), ("Dark", "dark"), ("Aero", "aero")];

pub fn build_css(accent: &str, mode: &str) -> String {
    let p = match mode {
        "aero" => &AERO_PALETTE,
        "dark" => &DARK,
        "light" => &LIGHT,
        _ => &SYSTEM,
    };
    // "theme" = the GTK theme's selection colour; otherwise a hex colour.
    let accent = if accent == "theme" && mode == "aero" {
        "#2a8fd6"
    } else if accent == "theme" {
        "@theme_selected_bg_color"
    } else if accent.starts_with('#') && accent.len() <= 9 && accent[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        accent
    } else {
        ACCENTS[0].1
    };
    let css = TEMPLATE
        .replace("@@accent@@", accent)
        .replace("@@bg@@", p.bg)
        .replace("@@fg_dim@@", p.fg_dim)
        .replace("@@fg@@", p.fg)
        .replace("@@pane_bg@@", p.pane_bg)
        .replace("@@surface@@", p.surface)
        .replace("@@hover@@", p.hover)
        .replace("@@border@@", p.border);
    if mode == "aero" { css + AERO } else { css }
}

pub fn apply(provider: &CssProvider, accent: &str, mode: &str) {
    #[allow(deprecated)]
    provider.load_from_data(&build_css(accent, mode));
    if let Some(s) = gtk::Settings::default() {
        // In "system" mode leave the XFCE theme's own light/dark choice alone.
        s.set_gtk_application_prefer_dark_theme(mode == "dark");
    }
}

pub fn install(provider: &CssProvider) {
    if let Some(display) = gdk::Display::default() {
        #[allow(deprecated)]
        gtk::style_context_add_provider_for_display(
            &display,
            provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
