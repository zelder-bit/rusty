//! GTK bookmarks (shared with Thunar) and default-file-manager wiring.

use gtk::{gio, glib, prelude::*};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

pub const APP_ID: &str = "io.github.zelder_bit.Rusty";
pub const DESKTOP_ID: &str = "rusty.desktop";
pub const HELPER_NAME: &str = "rusty";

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
            let label = if label.is_empty() { crate::fileops::base(&f) } else { label.to_string() };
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

fn set_helpers_rc(file_manager: &str) -> Result<(), String> {
    let rc = helpers_rc();
    if let Some(dir) = rc.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("helpers.rc: {e}"))?;
    }
    let mut lines: Vec<String> = fs::read_to_string(&rc)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with("FileManager="))
        .map(String::from)
        .collect();
    lines.push(format!("FileManager={file_manager}"));
    fs::write(&rc, lines.join("\n") + "\n").map_err(|e| format!("helpers.rc: {e}"))
}

const FOLDER_TYPES: [&str; 2] = ["inode/directory", "x-directory/normal"];

/// Register Rusty as the default folder handler (xdg-mime) and as the
/// XFCE preferred File Manager (Settings > Default Applications).
/// Returns the problems hit, if any. Also used by `rusty --set-default`.
pub fn make_default() -> Vec<String> {
    let mut problems = vec![];
    match app_by_id(DESKTOP_ID) {
        None => problems.push(format!("{DESKTOP_ID} is not installed; run install.sh first")),
        Some(info) => {
            for mime in FOLDER_TYPES {
                if let Err(e) = info.set_as_default_for_type(mime) {
                    problems.push(format!("{mime}: {}", e.message()));
                }
            }
        }
    }
    if let Err(e) = set_helpers_rc(HELPER_NAME) {
        problems.push(e);
    }
    problems
}

/// Hand folders back to Thunar if Rusty is currently the default
/// (`rusty --unset-default`, used by `install.sh --uninstall`).
pub fn unset_default() -> Vec<String> {
    let mut problems = vec![];
    let rc = fs::read_to_string(helpers_rc()).unwrap_or_default();
    if rc.lines().any(|l| l == format!("FileManager={HELPER_NAME}")) {
        if let Err(e) = set_helpers_rc("thunar") {
            problems.push(e);
        }
    }
    let ours = gio::AppInfo::default_for_type("inode/directory", false)
        .and_then(|a| a.id())
        .is_some_and(|id| id == DESKTOP_ID);
    if ours {
        if let Some(thunar) = app_by_id("thunar.desktop").or_else(|| app_by_id("Thunar.desktop")) {
            for mime in FOLDER_TYPES {
                if let Err(e) = thunar.set_as_default_for_type(mime) {
                    problems.push(format!("{mime}: {}", e.message()));
                }
            }
        }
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
