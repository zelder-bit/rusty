//! Settings storage, GTK bookmarks (shared with Thunar) and default-app wiring.

use gtk::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

pub const APP_ID: &str = "io.github.zelder_bit.Rusty";
pub const DESKTOP_ID: &str = "rusty.desktop";
pub const HELPER_NAME: &str = "rusty";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub accent: String,
    pub mode: String,
    pub view: String,
    pub show_hidden: bool,
    pub sort: String,
    pub sort_reverse: bool,
    pub window: (i32, i32),
    /// Use the window manager's (xfwm4) title bar instead of a GTK header bar.
    pub system_titlebar: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accent: "theme".into(),
            mode: "system".into(),
            view: "tiles".into(),
            show_hidden: false,
            sort: "name".into(),
            sort_reverse: false,
            window: (1100, 700),
            system_titlebar: true,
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

// ---------- GTK bookmarks ----------

fn bookmarks_file() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0").join("bookmarks")
}

pub fn read_bookmarks() -> Vec<(gio::File, String)> {
    let Ok(text) = fs::read_to_string(bookmarks_file()) else {
        return vec![];
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (uri, label) = l.trim().split_once(' ').unwrap_or((l.trim(), ""));
            let f = gio::File::for_uri(uri);
            let label = if label.is_empty() {
                f.basename()
                    .map(|b| b.to_string_lossy().into_owned())
                    .unwrap_or_else(|| uri.to_string())
            } else {
                label.to_string()
            };
            (f, label)
        })
        .collect()
}

pub fn add_bookmark(folder: &gio::File) -> bool {
    let uri = folder.uri();
    if read_bookmarks().iter().any(|(f, _)| f.uri() == uri) {
        return false;
    }
    let path = bookmarks_file();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut fh) => writeln!(fh, "{uri}").is_ok(),
        Err(_) => false,
    }
}

pub fn remove_bookmark(folder: &gio::File) {
    let uri = folder.uri();
    let path = bookmarks_file();
    let Ok(text) = fs::read_to_string(&path) else { return };
    let keep: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && l.split(' ').next() != Some(uri.as_str()))
        .collect();
    let mut out = keep.join("\n");
    out.push('\n');
    let _ = fs::write(path, out);
}

// ---------- default file manager ----------

pub fn app_by_id(id: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::all().into_iter().find(|a| a.id().as_deref() == Some(id))
}

fn helpers_rc() -> PathBuf {
    glib::user_config_dir().join("xfce4").join("helpers.rc")
}

/// Register Rusty as the default folder handler (xdg-mime) and as the
/// XFCE preferred File Manager (Settings > Default Applications).
/// Returns the problems hit, if any.
pub fn make_default() -> Vec<String> {
    let mut problems = vec![];
    match app_by_id(DESKTOP_ID) {
        None => problems.push(format!("{DESKTOP_ID} is not installed; run install.sh first")),
        Some(info) => {
            for mime in ["inode/directory", "x-directory/normal"] {
                if let Err(e) = info.set_as_default_for_type(mime) {
                    problems.push(format!("{mime}: {}", e.message()));
                }
            }
        }
    }
    let rc = helpers_rc();
    if let Some(dir) = rc.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let mut lines: Vec<String> = fs::read_to_string(&rc)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with("FileManager="))
        .map(String::from)
        .collect();
    lines.push(format!("FileManager={HELPER_NAME}"));
    if let Err(e) = fs::write(&rc, lines.join("\n") + "\n") {
        problems.push(format!("helpers.rc: {e}"));
    }
    problems
}

pub fn open_terminal(dir: &std::path::Path) -> bool {
    use std::process::Command;
    let mut cmds: Vec<Vec<String>> = vec![];
    let d = dir.to_string_lossy().to_string();
    if glib::find_program_in_path("exo-open").is_some() {
        cmds.push(vec!["exo-open".into(), "--working-directory".into(), d.clone(), "--launch".into(), "TerminalEmulator".into()]);
    }
    for t in ["xfce4-terminal", "x-terminal-emulator", "gnome-terminal", "konsole", "xterm"] {
        if glib::find_program_in_path(t).is_some() {
            cmds.push(vec![t.into()]);
        }
    }
    for c in cmds {
        if let Ok(mut child) = Command::new(&c[0]).args(&c[1..]).current_dir(dir).spawn() {
            // Reap the child so it doesn't linger as a zombie.
            std::thread::spawn(move || child.wait());
            return true;
        }
    }
    false
}
