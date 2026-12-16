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
    if let Err(e) = write_service_files() {
        problems.push(e);
    }
    if let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        // The bus may not have read our service file yet (it only watches
        // folders that existed at login), so it would still start Thunar.
        reload_bus_config(&conn);
        // A Thunar daemon holding "Show in folder" would keep it until logout.
        crate::dbus::quit_idle_thunar(&conn);
    }
    problems
}

/// Rusty is the XFCE preferred file manager or the `inode/directory` default.
pub fn is_default() -> bool {
    let rc = fs::read_to_string(helpers_rc()).unwrap_or_default();
    rc.lines().any(|l| l == format!("FileManager={HELPER_NAME}"))
        || gio::AppInfo::default_for_type("inode/directory", false)
            .and_then(|a| a.id())
            .is_some_and(|id| id == DESKTOP_ID)
}

// ---------- "Show in folder" (org.freedesktop.FileManager1) ----------

const SERVICE_MARK: &str = "# Written by Rusty";

/// Overrides Thunar's D-Bus activation file of the same name: the user's
/// data dir is searched before /usr/share, so the first match wins.
fn service_file() -> PathBuf {
    glib::user_data_dir()
        .join("dbus-1")
        .join("services")
        .join(format!("{}.service", crate::dbus::NAME))
}

/// Starts `rusty --daemon` at login so Rusty holds the name before (or takes
/// it from) the Thunar daemon in XFCE's default session.
fn autostart_file() -> PathBuf {
    glib::user_config_dir().join("autostart").join("rusty-daemon.desktop")
}

/// The installed binary, as named by rusty.desktop (else this one).
fn installed_exe() -> Option<PathBuf> {
    app_by_id(DESKTOP_ID)
        .and_then(|a| a.executable())
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::current_exe().ok())
}

fn service_files() -> Option<[(PathBuf, String); 2]> {
    let exe = installed_exe()?;
    let exe = exe.to_string_lossy();
    let service = format!(
        "{SERVICE_MARK} so \"Show in folder\" opens Rusty; removed by rusty --unset-default.\n\
         [D-BUS Service]\n\
         Name={}\n\
         Exec={exe} --gapplication-service\n",
        crate::dbus::NAME
    );
    let autostart = format!(
        "{SERVICE_MARK}; removed by rusty --unset-default.\n\
         [Desktop Entry]\n\
         Type=Application\n\
         Name=Rusty\n\
         Comment=Keep Rusty ready to open folders\n\
         Exec={exe} --daemon\n\
         Icon=rusty\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    Some([(service_file(), service), (autostart_file(), autostart)])
}

/// After `rusty --set-default` from a terminal: have Rusty hold "Show in
/// folder" now rather than from the next login. A Rusty that is already
/// running started before it was the default, so it is asked to start
/// serving; otherwise the background daemon is started.
pub fn start_serving(action: &str) {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return };
    let running = conn
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(APP_ID,).to_variant()),
            Some(glib::VariantTy::new("(b)").unwrap()),
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .is_ok_and(|r| r.child_get::<bool>(0));
    if running {
        // org.gtk.Actions on the running GApplication: activate(name, [], {}).
        let path = format!("/{}", APP_ID.replace('.', "/"));
        let args = (action, Vec::<glib::Variant>::new(), std::collections::HashMap::<String, glib::Variant>::new()).to_variant();
        let _ = conn.call_sync(
            Some(APP_ID),
            &path,
            "org.gtk.Actions",
            "Activate",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        );
    } else if let Some(exe) = installed_exe() {
        // Detached: it keeps running after this command exits.
        let _ = std::process::Command::new(exe)
            .arg("--daemon")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

/// Ask the session bus to re-read its service files.
fn reload_bus_config(conn: &gio::DBusConnection) {
    let _ = conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReloadConfig",
        None,
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
    );
}

fn write_service_files() -> Result<(), String> {
    let Some(files) = service_files() else {
        return Err("couldn't find the Rusty binary for \"Show in folder\"".into());
    };
    for (path, text) in files {
        if fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            continue;
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Keep the files current while Rusty is the default (they arrived in
/// 0.1.6, and the binary may have moved). The user may delete the autostart
/// entry to skip the daemon; only a missing service file is put back.
pub fn refresh_service_files() {
    let Some(files) = service_files() else { return };
    // No service file yet: set both up (first run after updating to 0.1.6).
    let fresh = !service_file().exists();
    for (path, text) in files {
        match fs::read_to_string(&path) {
            Ok(old) if old.starts_with(SERVICE_MARK) && old != text => {
                let _ = fs::write(&path, text);
            }
            Err(_) if fresh || path == service_file() => {
                let _ = fs::create_dir_all(path.parent().unwrap_or(&path));
                let _ = fs::write(&path, text);
            }
            _ => {}
        }
    }
}

fn remove_service_files() {
    for path in [service_file(), autostart_file()] {
        if fs::read_to_string(&path).is_ok_and(|t| t.starts_with(SERVICE_MARK)) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Hand folders back to Thunar if Rusty is currently the default
/// (`rusty --unset-default`, used by `install.sh --uninstall`).
pub fn unset_default() -> Vec<String> {
    let mut problems = vec![];
    remove_service_files();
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

/// Plain text editors that only open files: given a folder they show an error.
const FILE_ONLY_EDITORS: &[&str] = &[
    "org.xfce.mousepad",
    "mousepad",
    "org.gnome.gedit",
    "gedit",
    "org.gnome.TextEditor",
    "xed",
    "pluma",
    "leafpad",
    "l3afpad",
];

/// Installed text and code editors that can open a whole folder (VS Code,
/// Zed, Sublime Text, Kate, Geany, JetBrains IDEs, Vim, Emacs and so on),
/// sorted by name. An editor is an app whose desktop entry lists the
/// TextEditor or IDE category.
pub fn folder_editors() -> Vec<gio::AppInfo> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<gio::AppInfo> = gio::AppInfo::all()
        .into_iter()
        .filter(|app| {
            let Some(id) = app.id() else { return false };
            let stem = id.trim_end_matches(".desktop");
            if !app.should_show() || id == DESKTOP_ID || FILE_ONLY_EDITORS.contains(&stem) {
                return false;
            }
            let kf = glib::KeyFile::new();
            if kf.load_from_data_dirs(format!("applications/{id}"), glib::KeyFileFlags::NONE).is_err() {
                return false;
            }
            let cats = kf.string_list("Desktop Entry", "Categories").unwrap_or_default();
            cats.iter().any(|c| c == "TextEditor" || c == "IDE") && seen.insert(app.display_name().to_lowercase())
        })
        .collect();
    out.sort_by_key(|a| a.display_name().to_lowercase());
    out
}

/// Run `argv` in a new terminal window, starting in `dir`. When the program
/// ends the terminal keeps a shell open there, so its output stays readable.
pub fn run_in_terminal(dir: &std::path::Path, argv: &[String]) -> Result<(), String> {
    use std::process::Command;
    // sh -c '"$@"; exec "${SHELL:-sh}"' sh PROGRAM ARGS…  (no quoting needed)
    let mut inner: Vec<String> = vec!["sh".into(), "-c".into(), r#""$@"; exec "${SHELL:-sh}""#.into(), "sh".into()];
    inner.extend(argv.iter().cloned());
    let d = dir.to_string_lossy().to_string();
    let mut cmds: Vec<Vec<String>> = vec![];
    let mut with = |prog: &str, before: &[&str]| {
        if glib::find_program_in_path(prog).is_some() {
            let mut c: Vec<String> = std::iter::once(prog).chain(before.iter().copied()).map(String::from).collect();
            c.extend(inner.iter().cloned());
            cmds.push(c);
        }
    };
    let wd = format!("--working-directory={d}");
    with("xfce4-terminal", &[&wd, "-x"]);
    with("x-terminal-emulator", &["-e"]);
    with("gnome-terminal", &[&wd, "--"]);
    with("konsole", &["--workdir", &d, "-e"]);
    with("kitty", &["--directory", &d]);
    with("alacritty", &["--working-directory", &d, "-e"]);
    with("foot", &[&wd]);
    with("xterm", &["-e"]);
    for c in cmds {
        if let Ok(mut child) = Command::new(&c[0]).args(&c[1..]).current_dir(dir).spawn() {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    Err("Couldn't find a terminal to open".into())
}
