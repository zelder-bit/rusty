//! User preferences, stored as JSON in ~/.config/rusty/settings.json.

use gtk::glib;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Colour scheme. `System` follows the desktop's GTK theme.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
    Aero,
    Blocks,
    Retro,
    BubbleWrap,
    Pinball,
    Doughnut,
}

impl Mode {
    pub const ALL: [Mode; 9] = [
        Mode::System, Mode::Light, Mode::Dark, Mode::Aero, Mode::Blocks, Mode::Retro, Mode::BubbleWrap,
        Mode::Pinball, Mode::Doughnut,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mode::System => "System theme",
            Mode::Light => "Light",
            Mode::Dark => "Dark",
            Mode::Aero => "Aero",
            Mode::Blocks => "Blocks",
            Mode::Retro => "Retro",
            Mode::BubbleWrap => "Bubble Wrap",
            Mode::Pinball => "Pinball",
            Mode::Doughnut => "Doughnut",
        }
    }

    /// Whether this mode asks GTK for a dark variant (None: leave the theme's choice).
    pub fn prefer_dark(self) -> Option<bool> {
        match self {
            Mode::System => None,
            Mode::Dark | Mode::Blocks | Mode::Pinball => Some(true),
            Mode::Light | Mode::Aero | Mode::Retro | Mode::BubbleWrap | Mode::Doughnut => Some(false),
        }
    }
}

/// Accent colour: the GTK theme's selection colour, or a fixed hex colour.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(from = "String", into = "String")]
pub enum Accent {
    #[default]
    Theme,
    Hex(String),
}

impl From<String> for Accent {
    fn from(s: String) -> Self {
        let valid = s.len() <= 9 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit());
        if valid { Accent::Hex(s.to_lowercase()) } else { Accent::Theme }
    }
}

impl From<Accent> for String {
    fn from(a: Accent) -> String {
        match a {
            Accent::Theme => "theme".into(),
            Accent::Hex(h) => h,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Tiles,
    List,
}

impl View {
    /// Name of the page in the view stack.
    pub fn page(self) -> &'static str {
        match self {
            View::Tiles => "tiles",
            View::List => "list",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Size,
    Type,
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [SortKey::Name, SortKey::Modified, SortKey::Size, SortKey::Type];

    pub fn id(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Modified => "modified",
            SortKey::Size => "size",
            SortKey::Type => "type",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|k| k.id() == id).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Sort by Name",
            SortKey::Modified => "Sort by Date Modified",
            SortKey::Size => "Sort by Size",
            SortKey::Type => "Sort by Type",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub accent: Accent,
    pub mode: Mode,
    pub view: View,
    pub show_hidden: bool,
    pub sort: SortKey,
    pub sort_reverse: bool,
    pub window: (i32, i32),
    /// Use the window manager's title bar instead of a GTK header bar.
    pub system_titlebar: bool,
    /// Draw the icon theme's full-colour icons instead of its one-colour ones.
    pub full_colour_icons: bool,
    /// Look for a new release (at most daily) when Rusty starts.
    pub auto_update_check: bool,
    /// When that check last ran (Unix seconds).
    pub last_update_check: i64,
    /// AI actions: which provider and model to use.
    pub ai: AiSettings,
}

/// AI settings. Provider ids are `"auto"` or `"<kind>:<name>"` (e.g.
/// `"cli:opencode"`; an HTTP backend would add `"api:..."` ids), and models
/// are remembered per provider so switching back keeps the old choice.
/// API keys never go here: they belong in the desktop keyring.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AiSettings {
    pub provider: String,
    /// Provider id -> model ("" or missing: the provider's default).
    pub models: std::collections::BTreeMap<String, String>,
    pub search: SearchMode,
}

/// Which search "Search with AI" uses.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    /// The built-in model once it's downloaded, the AI tool until then.
    #[default]
    Auto,
    /// The built-in, offline model.
    Builtin,
    /// The AI tool (CLI) picked above.
    Ai,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self { provider: "auto".into(), models: Default::default(), search: SearchMode::Auto }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accent: Accent::Theme,
            mode: Mode::System,
            view: View::Tiles,
            show_hidden: false,
            sort: SortKey::Name,
            sort_reverse: false,
            window: (1100, 700),
            system_titlebar: true,
            full_colour_icons: false,
            auto_update_check: true,
            last_update_check: 0,
            ai: AiSettings::default(),
        }
    }
}

fn config_file() -> PathBuf {
    glib::user_config_dir().join("rusty").join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        fs::read_to_string(config_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_file();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(tmp, path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_old_and_partial_files() {
        let s: Settings = serde_json::from_str(r##"{"accent":"theme","mode":"aero","sort":"size","view":"list"}"##).unwrap();
        assert_eq!(s.accent, Accent::Theme);
        assert_eq!(s.mode, Mode::Aero);
        assert_eq!(s.sort, SortKey::Size);
        assert_eq!(s.view, View::List);
        assert!(s.system_titlebar);
        assert!(!s.full_colour_icons);
        assert!(s.auto_update_check);
        assert_eq!(s.ai.provider, "auto");
        let s: Settings = serde_json::from_str(r##"{"ai":{"provider":"cli:opencode","models":{"cli:opencode":"deepseek/deepseek-chat"}}}"##).unwrap();
        assert_eq!(s.ai.models["cli:opencode"], "deepseek/deepseek-chat");
        assert_eq!(s.ai.search, SearchMode::Auto);
        let s: Settings = serde_json::from_str(r##"{"accent":"#C62845"}"##).unwrap();
        assert_eq!(s.accent, Accent::Hex("#c62845".into()));
        let s: Settings = serde_json::from_str(r##"{"accent":"red; } * { color: x"}"##).unwrap();
        assert_eq!(s.accent, Accent::Theme);
    }

    #[test]
    fn roundtrip() {
        let s = Settings { accent: Accent::Hex("#1f6fd1".into()), sort: SortKey::Modified, full_colour_icons: true, ..Default::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.accent, s.accent);
        assert_eq!(back.sort, SortKey::Modified);
        assert!(back.full_colour_icons);
    }
}
