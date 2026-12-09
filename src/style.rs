//! Flat, tile-based styling. The CSS lives in `data/style.css` (plus
//! `data/fixed.css` for every mode but System, and `data/aero.css`, `data/blocks.css`, `data/retro.css` or `data/bubblewrap.css` for Aero, Blocks, Retro and Bubble Wrap mode); `@@name@@` tokens are filled from the
//! mode's palette at runtime so the accent colour and mode change live.

use crate::settings::{Accent, Mode};
use gtk::{CssProvider, gdk};
use std::cell::Cell;

const TEMPLATE: &str = include_str!("../data/style.css");
const AERO: &str = include_str!("../data/aero.css");
const BLOCKS: &str = include_str!("../data/blocks.css");
const RETRO: &str = include_str!("../data/retro.css");
const BUBBLE_WRAP: &str = include_str!("../data/bubblewrap.css");
const FIXED: &str = include_str!("../data/fixed.css");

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
    /// Accent used when the user picked "Theme" as accent.
    theme_accent: &'static str,
}

impl Mode {
    fn palette(self) -> Palette {
        match self {
            // Standard named colours every GTK theme defines, so this follows
            // whatever theme XFCE has selected (via XSettings).
            Mode::System => Palette {
                bg: "@theme_bg_color",
                fg: "@theme_fg_color",
                fg_dim: "alpha(@theme_fg_color, 0.6)",
                pane_bg: "shade(@theme_bg_color, 0.94)",
                surface: "@theme_base_color",
                hover: "alpha(@theme_fg_color, 0.07)",
                border: "alpha(@theme_fg_color, 0.12)",
                theme_accent: "@theme_selected_bg_color",
            },
            Mode::Light => Palette {
                bg: "#f4f4f4",
                fg: "#1d1d1d",
                fg_dim: "#6b6b6b",
                pane_bg: "#e8e8e8",
                surface: "#ffffff",
                hover: "rgba(0,0,0,0.06)",
                border: "rgba(0,0,0,0.10)",
                theme_accent: "@theme_selected_bg_color",
            },
            Mode::Dark => Palette {
                bg: "#1a1a1a",
                fg: "#f2f2f2",
                fg_dim: "#9a9a9a",
                pane_bg: "#111111",
                surface: "#242424",
                hover: "rgba(255,255,255,0.07)",
                border: "rgba(255,255,255,0.10)",
                theme_accent: "@theme_selected_bg_color",
            },
            // Frutiger Aero: Aqua Fetch's sky painting behind glossy aqua
            // glass; data/aero.css layers the art and the gloss on top.
            Mode::Aero => Palette {
                bg: "#d9f1ff",
                fg: "#0b2e47",
                fg_dim: "#3f6b8a",
                pane_bg: "rgba(255,255,255,0.55)",
                surface: "#ffffff",
                hover: "rgba(40,180,230,0.14)",
                border: "rgba(60,140,190,0.40)",
                theme_accent: "#139fe0",
            },
            // Earthy voxel world; data/blocks.css adds textures and the pixel font.
            Mode::Blocks => Palette {
                bg: "#26221f",
                fg: "#f3ead8",
                fg_dim: "#b3a487",
                pane_bg: "#3a2a1c",
                surface: "#3d3631",
                hover: "rgba(255,240,200,0.10)",
                border: "rgba(0,0,0,0.55)",
                theme_accent: "#5f9e3a",
            },
            // Mid-90s desktop: teal backdrop, grey bevelled blocks, navy
            // highlights; data/retro.css draws the bevels.
            Mode::Retro => Palette {
                bg: "#008080",
                fg: "#000000",
                fg_dim: "#404040",
                pane_bg: "#c0c0c0",
                surface: "#ffffff",
                hover: "rgba(0,0,128,0.10)",
                border: "#808080",
                theme_accent: "#000080",
            },
            // Packing boxes: kraft cardboard chrome, tape and peanuts, and
            // bubble wrap over whatever is selected; data/bubblewrap.css.
            Mode::BubbleWrap => Palette {
                bg: "#c49a66",
                fg: "#2b1c0e",
                fg_dim: "#6a4c2e",
                pane_bg: "#b0844f",
                surface: "#f7f1e3",
                hover: "rgba(255,250,235,0.22)",
                border: "rgba(70,40,15,0.35)",
                theme_accent: "#c8321f",
            },
        }
    }
}

/// Whether the "Theme" accent follows the XFCE theme's selection colour in
/// this mode (false: the mode brings its own accent, e.g. Aero's sky blue).
pub fn theme_accent_follows_xfce(mode: Mode) -> bool {
    mode.palette().theme_accent.starts_with('@')
}

pub fn build_css(accent: &Accent, mode: Mode) -> String {
    let p = mode.palette();
    let accent = match accent {
        Accent::Theme => p.theme_accent,
        Accent::Hex(h) => h.as_str(), // validated when the settings were read
    };
    let css = match mode {
        // The XFCE theme mode is meant to look like the theme: no base layer.
        Mode::System => TEMPLATE.to_string(),
        Mode::Aero => format!("{TEMPLATE}\n{FIXED}\n{AERO}"),
        Mode::Blocks => format!("{TEMPLATE}\n{FIXED}\n{BLOCKS}"),
        Mode::Retro => format!("{TEMPLATE}\n{FIXED}\n{RETRO}"),
        Mode::BubbleWrap => format!("{TEMPLATE}\n{FIXED}\n{BUBBLE_WRAP}"),
        Mode::Light | Mode::Dark => format!("{TEMPLATE}\n{FIXED}"),
    };
    css.replace("@@accent@@", accent)
        .replace("@@theme_accent@@", p.theme_accent)
        .replace("@@bg@@", p.bg)
        .replace("@@fg_dim@@", p.fg_dim)
        .replace("@@fg@@", p.fg)
        .replace("@@pane_bg@@", p.pane_bg)
        .replace("@@surface@@", p.surface)
        .replace("@@hover@@", p.hover)
        .replace("@@border@@", p.border)
        .replace("@@tex@@", &crate::blocks::texture_dir().to_string_lossy())
        .replace("@@pixel_font@@", crate::blocks::FONT_FAMILY)
        .replace("@@wrap@@", &crate::packing::texture_dir().to_string_lossy())
        .replace("@@aero_bg@@", &crate::aero::background_path().to_string_lossy())
}

thread_local! {
    /// GTK's prefer-dark value before Rusty touched it, restored in System mode.
    static ORIGINAL_PREFER_DARK: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn apply(provider: &CssProvider, accent: &Accent, mode: Mode) {
    #[allow(deprecated)]
    provider.load_from_data(&build_css(accent, mode));
    if let Some(s) = gtk::Settings::default() {
        let original = ORIGINAL_PREFER_DARK.with(|o| {
            let v = o.get().unwrap_or_else(|| s.is_gtk_application_prefer_dark_theme());
            o.set(Some(v));
            v
        });
        s.set_gtk_application_prefer_dark_theme(mode.prefer_dark().unwrap_or(original));
    }
}

/// Above `~/.config/gtk-4.0/gtk.css` (USER priority): dark GTK themes often
/// install a stylesheet there, and at APPLICATION priority it beat Rusty's own
/// colours, leaving Light mode with dark panes and unreadable text.
const PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_USER + 1;

pub fn install(provider: &CssProvider) {
    if let Some(display) = gdk::Display::default() {
        #[allow(deprecated)]
        gtk::style_context_add_provider_for_display(&display, provider, PRIORITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_tokens_left() {
        for mode in Mode::ALL {
            for accent in [Accent::Theme, Accent::Hex("#c62845".into())] {
                let css = build_css(&accent, mode);
                assert!(!css.contains("@@"), "{mode:?} left a token");
            }
        }
    }

    #[test]
    fn theme_swatch_previews_the_applied_accent() {
        for mode in Mode::ALL {
            let css = build_css(&Accent::Theme, mode);
            let applied = css.lines().next().unwrap()
                .strip_prefix("@define-color rusty_accent ").unwrap()
                .trim_end_matches(';').to_string();
            assert!(
                css.contains(&format!(".swatch.swatch-theme {{ background-color: {applied}; }}")),
                "{mode:?}: Theme swatch doesn't show {applied}"
            );
        }
    }
}
