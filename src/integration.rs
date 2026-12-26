//! GTK bookmarks (shared with other file managers) and default-file-manager wiring.

use crate::desktop;
use gtk::{gio, glib, prelude::*};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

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

/// The apps that can open `ctype`, recommended ones first, Rusty excluded.
pub fn apps_for(ctype: &str) -> Vec<gio::AppInfo> {
    let mut seen = std::collections::HashSet::new();
    let candidates = gio::AppInfo::recommended_for_type(ctype).into_iter().chain(gio::AppInfo::all_for_type(ctype));
    candidates.filter(|a| a.id().is_some_and(|id| id != DESKTOP_ID && seen.insert(id.to_string()))).collect()
}

pub fn app_by_id(id: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::all().into_iter().find(|a| a.id().as_deref() == Some(id))
}

fn helpers_rc() -> PathBuf {
    glib::user_config_dir().join("xfce4").join("helpers.rc")
}

const XFCE_KEY: &str = "FileManager";
/// Line of ours in helpers.rc (XFCE leaves it alone) with the value to put back.
const XFCE_BEFORE: &str = "FileManagerBeforeRusty";

fn helper<'a>(rc: &'a str, key: &str) -> Option<&'a str> {
    rc.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
}

/// `rc` with Rusty as XFCE's preferred file manager (`on`), or with the
/// earlier one back. One picked since is kept.
fn prefer_in_helpers(rc: &str, on: bool) -> String {
    let current = helper(rc, XFCE_KEY);
    let earlier = if current == Some(HELPER_NAME) { helper(rc, XFCE_BEFORE) } else { current };
    let (current, before) = if on { (Some(HELPER_NAME), earlier) } else { (earlier, None) };
    let others = rc.lines().filter(|l| ![XFCE_KEY, XFCE_BEFORE].iter().any(|k| helper(l, k).is_some()));
    let ours = [(XFCE_KEY, current), (XFCE_BEFORE, before)];
    let ours = ours.iter().filter_map(|(k, v)| v.map(|v| format!("{k}={v}")));
    others.map(String::from).chain(ours).map(|l| l + "\n").collect()
}

const FOLDER_TYPES: [&str; 2] = ["inode/directory", "x-directory/normal"];

/// The user's own default apps: for each file type a list, of which the first
/// installed one counts.
fn mimeapps_file() -> PathBuf {
    glib::user_config_dir().join("mimeapps.list")
}

/// `mimeapps` with Rusty first (`on`) or absent in the lists for folders. The
/// others stay behind it, so they take over again when Rusty goes.
fn prefer_in_mimeapps(mimeapps: &str, on: bool) -> Result<String, String> {
    let kf = glib::KeyFile::new();
    let flags = glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS;
    kf.load_from_data(mimeapps, flags).map_err(|e| format!("mimeapps.list: {}", e.message()))?;
    // Setting a default the usual way (GIO) also lists the app under "Added".
    for (group, first) in [("Default Applications", on), ("Added Associations", false)] {
        for mime in FOLDER_TYPES {
            let list = kf.value(group, mime).unwrap_or_default();
            let mut apps: Vec<&str> = list.split(';').filter(|a| !a.is_empty() && *a != DESKTOP_ID).collect();
            if first {
                apps.insert(0, DESKTOP_ID);
            }
            if apps.is_empty() {
                let _ = kf.remove_key(group, mime);
            } else {
                kf.set_value(group, mime, &format!("{};", apps.join(";")));
            }
        }
    }
    Ok(kf.to_data().to_string())
}

/// Rewrite one of the user's files with `edit`. A missing one counts as empty;
/// one that can't be read is left alone.
fn edit_file(path: &Path, edit: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let edited = edit(&text)?;
    if edited == text { Ok(()) } else { write_if_changed(path, &edited) }
}

// ---- switching

/// Register Rusty as the default folder handler (xdg-mime) and, on XFCE, as the
/// preferred File Manager (Settings > Default Applications).
/// Returns the problems hit, if any. Also used by `rusty --set-default`.
pub fn make_default() -> Vec<String> {
    let mut problems = vec![];
    if app_by_id(DESKTOP_ID).is_some() {
        problems.extend(edit_file(&mimeapps_file(), |t| prefer_in_mimeapps(t, true)).err());
    } else {
        problems.push(format!("{DESKTOP_ID} is not installed; run install.sh first"));
    }
    if desktop::is_xfce() {
        problems.extend(edit_file(&helpers_rc(), |t| Ok(prefer_in_helpers(t, true))).err());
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

/// Rusty is the `inode/directory` default or, on XFCE, the preferred file manager.
pub fn is_default() -> bool {
    let xfce = || fs::read_to_string(helpers_rc()).is_ok_and(|rc| helper(&rc, XFCE_KEY) == Some(HELPER_NAME));
    (desktop::is_xfce() && xfce()) || opens_folders()
}

fn opens_folders() -> bool {
    gio::AppInfo::default_for_type("inode/directory", false).and_then(|a| a.id()).is_some_and(|id| id == DESKTOP_ID)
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
    if activate_running(&conn, action) {
        return;
    }
    if let Some(exe) = installed_exe() {
        // Detached: it keeps running after this command exits.
        let _ = std::process::Command::new(exe)
            .arg("--daemon")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

fn has_owner(conn: &gio::DBusConnection, name: &str) -> bool {
    conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(name,).to_variant()),
        Some(glib::VariantTy::new("(b)").unwrap()),
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
    )
    .is_ok_and(|r| r.child_get::<bool>(0))
}

/// Activate an `app.*` action in the Rusty that is already running, if one is.
fn activate_running(conn: &gio::DBusConnection, action: &str) -> bool {
    let running = has_owner(conn, APP_ID);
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
    }
    running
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
        write_if_changed(&path, &text)?;
    }
    Ok(())
}

fn write_if_changed(path: &Path, text: &str) -> Result<(), String> {
    if fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    // Replaces the file in one go, so a crash can't leave half of the user's
    // settings. A link (dotfiles kept elsewhere) stays a link.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    glib::file_set_contents(target, text.as_bytes()).map_err(|e| format!("{}: {}", path.display(), e.message()))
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

/// The desktop's own file manager, or failing that any other than Rusty.
fn other_file_manager() -> Option<gio::AppInfo> {
    let mut others = gio::AppInfo::all_for_type("inode/directory");
    others.retain(|a| a.id().is_some_and(|id| id != DESKTOP_ID));
    let own = desktop::current().map(|d| d.file_manager);
    let own = others.iter().position(|a| a.id().as_deref() == own);
    // Code editors open folders too, so look for the category.
    let is_manager = |a: &gio::AppInfo| a.id().is_some_and(|id| categories(&id).iter().any(|c| c == "FileManager"));
    own.or_else(|| others.iter().position(is_manager)).map(|i| others.swap_remove(i))
}

/// Give folders back to the file manager picked before Rusty, or else to the
/// desktop's own (`rusty --unset-default`, used by `install.sh --uninstall`).
/// Changes nothing if another one has been picked since.
pub fn unset_default() -> Vec<String> {
    let mut problems = vec![];
    remove_service_files();
    problems.extend(edit_file(&helpers_rc(), |t| Ok(prefer_in_helpers(t, false))).err());
    // Before anything asks GIO for a default app: it reads this file only once.
    problems.extend(edit_file(&mimeapps_file(), |t| prefer_in_mimeapps(t, false)).err());
    // With nothing picked, any app that opens folders can come out as the
    // default, and until it's uninstalled that includes Rusty.
    let ours = opens_folders();
    if let Some(manager) = other_file_manager().filter(|_| ours) {
        for mime in FOLDER_TYPES {
            if let Err(e) = manager.set_as_default_for_type(mime) {
                problems.push(format!("{mime}: {}", e.message()));
            }
        }
    }
    problems
}

// ---------- other apps' file dialogs (xdg-desktop-portal) ----------
//
// Three files make xdg-desktop-portal ask Rusty: `rusty.portal` says Rusty
// can show file dialogs, a D-Bus service file starts it on request, and the
// user's portals.conf prefers it. The last one is the switch: without it the
// other two do nothing. The portal reads them only when it starts.

/// The first xdg-desktop-portal that looks for `.portal` files in the user's data folder.
const PORTAL_NEEDED: (u32, u32, u32) = (1, 20, 1);
const PORTAL_SERVICE: &str = "xdg-desktop-portal.service";
const PORTAL_DIR: &str = "xdg-desktop-portal";
const PREFERRED: &str = "preferred";
/// Group of ours in the user's conf (the portal reads only "preferred") with
/// the value to put back when switched off; empty if there was none.
const BEFORE: (&str, &str) = ("Rusty", "FileChooserBefore");

fn dialog_service_files() -> Option<[(PathBuf, String); 2]> {
    let exe = installed_exe()?;
    let data = glib::user_data_dir();
    let note = format!("{SERVICE_MARK} so it can show other apps' file dialogs; removed by rusty --unset-file-dialogs.\n");
    let (name, interface) = (crate::portal::NAME, crate::portal::INTERFACE);
    Some([
        (
            data.join(PORTAL_DIR).join("portals").join("rusty.portal"),
            format!("{note}[portal]\nDBusName={name}\nInterfaces={interface};\n"),
        ),
        (
            data.join("dbus-1").join("services").join(format!("{name}.service")),
            format!("{note}[D-BUS Service]\nName={name}\nExec={} --gapplication-service\n", exe.display()),
        ),
    ])
}

/// portals.conf names in the order the portal tries them in each folder.
fn portals_conf_names() -> Vec<String> {
    let mut names: Vec<String> = desktop::names().iter().map(|d| format!("{d}-portals.conf")).collect();
    if names.is_empty() {
        names.push("xfce-portals.conf".into());
    }
    names.push("portals.conf".into());
    names
}

fn first_portals_conf(folders: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let names = portals_conf_names();
    folders.into_iter().flat_map(|d| names.iter().map(move |n| d.join(PORTAL_DIR).join(n)).collect::<Vec<_>>()).find(|p| p.is_file())
}

fn user_portals_conf() -> Option<PathBuf> {
    first_portals_conf([glib::user_config_dir()])
}

/// The conf in use without one in the user's config folder. The portal reads
/// only the first it finds, so ours has to repeat what this one says.
fn system_portals_conf() -> String {
    let folders = glib::system_config_dirs()
        .into_iter()
        .chain([PathBuf::from("/etc"), glib::user_data_dir()])
        .chain(glib::system_data_dirs())
        .chain([PathBuf::from("/usr/share")]);
    first_portals_conf(folders).and_then(|p| fs::read_to_string(p).ok()).unwrap_or_else(|| "[preferred]\ndefault=gtk;\n".into())
}

/// `conf` with Rusty first (`on`) or absent in the list of programs for file
/// dialogs. Everything else in it is kept.
fn prefer_rusty(conf: &str, on: bool) -> Result<String, String> {
    let kf = glib::KeyFile::new();
    let bad = |e: glib::Error| format!("portals.conf: {}", e.message());
    kf.load_from_data(conf, glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS).map_err(bad)?;
    let list = |key: &str| kf.string_list(PREFERRED, key).map(|l| l.iter().map(|s| s.to_string()).collect::<Vec<_>>()).ok();
    let current = list(crate::portal::INTERFACE);
    let is_on = current.as_ref().is_some_and(|l| l.iter().any(|p| p == HELPER_NAME));
    if on && !is_on {
        let before = kf.value(PREFERRED, crate::portal::INTERFACE).unwrap_or_default();
        kf.set_value(BEFORE.0, BEFORE.1, &before);
    } else if !on {
        let before = kf.value(BEFORE.0, BEFORE.1).ok();
        let _ = kf.remove_group(BEFORE.0);
        // If the user has since taken Rusty out by hand, their edit stands.
        if let Some(before) = before.filter(|_| is_on) {
            if before.is_empty() {
                kf.remove_key(PREFERRED, crate::portal::INTERFACE).map_err(bad)?;
            } else {
                kf.set_value(PREFERRED, crate::portal::INTERFACE, &before);
            }
            return Ok(kf.to_data().to_string());
        }
    }
    let mut programs = match (current, on) {
        (Some(l), _) => l,
        (None, true) => list("default").unwrap_or_else(|| vec!["gtk".into()]),
        (None, false) => return Ok(kf.to_data().to_string()),
    };
    // "none" anywhere in the list switches file dialogs off altogether.
    programs.retain(|p| p != HELPER_NAME && !(on && p == "none"));
    if on {
        programs.insert(0, HELPER_NAME.into());
    }
    if programs.is_empty() {
        kf.remove_key(PREFERRED, crate::portal::INTERFACE).map_err(bad)?;
    } else {
        kf.set_value(PREFERRED, crate::portal::INTERFACE, &format!("{};", programs.join(";")));
    }
    Ok(kf.to_data().to_string())
}

/// Whether other apps' file dialogs are set to come from Rusty.
pub fn has_file_dialogs() -> bool {
    let Some(text) = user_portals_conf().and_then(|p| fs::read_to_string(p).ok()) else { return false };
    let kf = glib::KeyFile::new();
    kf.load_from_data(&text, glib::KeyFileFlags::NONE).is_ok()
        && kf.string_list(PREFERRED, crate::portal::INTERFACE).is_ok_and(|l| l.iter().any(|p| p == HELPER_NAME))
}

/// Write the files that make the portal ask Rusty. Also run at start-up while
/// switched on, in case the binary has moved or the system's conf changed.
pub fn write_dialog_files() -> Result<(), String> {
    let files = dialog_service_files().ok_or("couldn't find the Rusty binary for file dialogs")?;
    for (path, text) in files {
        write_if_changed(&path, &text)?;
    }
    // A conf of the user's own is edited; otherwise ours is a copy of the system's.
    let existing = user_portals_conf();
    let path = existing.unwrap_or_else(|| glib::user_config_dir().join(PORTAL_DIR).join(&portals_conf_names()[0]));
    let own = match fs::read_to_string(&path) {
        Ok(text) => Some(text).filter(|t| !t.starts_with(SERVICE_MARK)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let text = match own {
        Some(text) => prefer_rusty(&text, true)?,
        None => format!(
            "{SERVICE_MARK} from the system's file; rewritten when Rusty starts, removed by rusty --unset-file-dialogs.\n{}",
            prefer_rusty(&system_portals_conf(), true)?
        ),
    };
    write_if_changed(&path, &text)
}

fn remove_dialog_files() -> Result<(), String> {
    // The conf first: it is what sends the portal to Rusty.
    if let Some(path) = user_portals_conf() {
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if text.starts_with(SERVICE_MARK) {
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        } else {
            write_if_changed(&path, &prefer_rusty(&text, false)?)?;
        }
    }
    for (path, _) in dialog_service_files().into_iter().flatten() {
        if fs::read_to_string(&path).is_ok_and(|t| t.starts_with(SERVICE_MARK)) {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

/// "xdg-desktop-portal 1.20.3" as numbers.
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut n = text.split_whitespace().last()?.split('.').map(|p| p.parse::<u32>().ok());
    Some((n.next()??, n.next()??, n.next().flatten().unwrap_or(0)))
}

/// Check that the installed xdg-desktop-portal can use Rusty.
fn check_portal_version() -> Result<(), String> {
    let kf = glib::KeyFile::new();
    let exe = kf
        .load_from_data_dirs("dbus-1/services/org.freedesktop.portal.Desktop.service", glib::KeyFileFlags::NONE)
        .and_then(|_| kf.string("D-BUS Service", "Exec"))
        .map_err(|_| "xdg-desktop-portal is not installed, so other apps can't ask Rusty for files".to_string())?;
    let out = std::process::Command::new(exe.split_whitespace().next().unwrap_or_default()).arg("--version").output();
    let found = out.ok().and_then(|o| parse_version(&String::from_utf8_lossy(&o.stdout)));
    match found {
        Some(v) if v >= PORTAL_NEEDED => Ok(()),
        Some((a, b, c)) => {
            let (x, y, z) = PORTAL_NEEDED;
            Err(format!("this needs xdg-desktop-portal {x}.{y}.{z} or newer; {a}.{b}.{c} is installed"))
        }
        None => Err("couldn't tell which version of xdg-desktop-portal is installed".into()),
    }
}

/// Have other apps' open and save dialogs come from Rusty, or stop that.
/// Returns the problems hit, if any. `serve_action` makes a running Rusty
/// start answering. Blocks while the portal restarts, and the portal waits
/// for Rusty then, so never call this on the UI thread.
pub fn set_file_dialogs(on: bool, serve_action: &str) -> Vec<String> {
    let was_on = has_file_dialogs();
    let written = if on { check_portal_version().and_then(|_| write_dialog_files()) } else { remove_dialog_files() };
    if let Err(e) = written {
        return vec![e];
    }
    if !on && !was_on {
        return vec![]; // nothing to undo, so leave the portal running
    }
    let mut problems = vec![];
    if let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        reload_bus_config(&conn);
        if on && activate_running(&conn, serve_action) {
            // One started before an update that brought this can't answer, and
            // no second Rusty can start beside it. Switch off again, or other
            // apps would have no file dialogs at all.
            let answering = (0..20).any(|i| {
                std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 0 } else { 100 }));
                has_owner(&conn, crate::portal::NAME)
            });
            if !answering {
                problems.push("an older Rusty is still running; quit it (or log out and back in), then switch this on again".into());
                problems.extend(remove_dialog_files().err());
                reload_bus_config(&conn);
            }
        }
    }
    let restarted = std::process::Command::new("systemctl").args(["--user", "try-restart", PORTAL_SERVICE]).output();
    if !restarted.is_ok_and(|o| o.status.success()) {
        problems.push("couldn't restart xdg-desktop-portal; log out and back in for this to take effect".into());
    }
    problems
}

/// The menu categories in an app's desktop entry.
fn categories(id: &str) -> Vec<String> {
    let kf = glib::KeyFile::new();
    if kf.load_from_data_dirs(format!("applications/{id}"), glib::KeyFileFlags::NONE).is_err() {
        return vec![];
    }
    let list = kf.string_list("Desktop Entry", "Categories").unwrap_or_default();
    list.iter().map(|c| c.to_string()).collect()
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
            categories(&id).iter().any(|c| c == "TextEditor" || c == "IDE") && seen.insert(app.display_name().to_lowercase())
        })
        .collect();
    out.sort_by_key(|a| a.display_name().to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialogs(conf: &str) -> Option<String> {
        let kf = glib::KeyFile::new();
        kf.load_from_data(conf, glib::KeyFileFlags::NONE).unwrap();
        kf.string(PREFERRED, crate::portal::INTERFACE).ok().map(|s| s.to_string())
    }

    #[test]
    fn portals_conf_keeps_the_rest() {
        let xfce = "[preferred]\ndefault=gtk;\norg.freedesktop.impl.portal.Wallpaper=xapp;gtk;\n";
        let on = prefer_rusty(xfce, true).unwrap();
        assert_eq!(dialogs(&on).as_deref(), Some("rusty;gtk;"));
        assert!(on.contains("default=gtk;") && on.contains("Wallpaper=xapp;gtk;"));
        assert_eq!(prefer_rusty(&on, true).unwrap(), on, "switching on twice changes nothing");

        // A user's own choice comes back when Rusty is switched off.
        let own = "# mine\n[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=kde;gtk\n";
        let on = prefer_rusty(own, true).unwrap();
        assert_eq!(dialogs(&on).as_deref(), Some("rusty;kde;gtk;"));
        let off = prefer_rusty(&on, false).unwrap();
        assert_eq!(off.trim_end(), own.trim_end());
        for own in ["[preferred]\ndefault=gtk;\n", "[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=none\n"] {
            let on = prefer_rusty(&prefer_rusty(own, true).unwrap(), true).unwrap();
            assert!(dialogs(&on).unwrap().starts_with("rusty;"));
            assert_eq!(prefer_rusty(&on, false).unwrap().trim_end(), own.trim_end());
        }
        // An edit made while it was on is kept.
        let edited = prefer_rusty(own, true).unwrap().replace("=rusty;kde;gtk;", "=lxqt;");
        assert_eq!(dialogs(&prefer_rusty(&edited, false).unwrap()).as_deref(), Some("lxqt;"));

        let none = prefer_rusty("[preferred]\ndefault=none\n", true).unwrap();
        assert_eq!(dialogs(&none).as_deref(), Some("rusty;"));
        assert_eq!(dialogs(&prefer_rusty(&none, false).unwrap()), None);
        assert_eq!(prefer_rusty(xfce, false).unwrap(), xfce);
        assert!(prefer_rusty("not a conf", true).is_err(), "never overwrite what we can't read");
    }

    #[test]
    fn earlier_file_managers_come_back() {
        let own = "[Default Applications]\ntext/plain=xed.desktop\ninode/directory=nemo.desktop;thunar.desktop;\n\n[Added Associations]\ninode/directory=code.desktop;\n";
        let on = prefer_in_mimeapps(own, true).unwrap();
        assert!(on.contains("inode/directory=rusty.desktop;nemo.desktop;thunar.desktop;"));
        assert_eq!(prefer_in_mimeapps(&on, true).unwrap(), on, "switching on twice changes nothing");
        assert_eq!(prefer_in_mimeapps(&on, false).unwrap(), own);
        assert_eq!(prefer_in_mimeapps(own, false).unwrap(), own, "nothing to undo");

        // Set by GIO, as 0.3.6 and older did, there's no earlier choice left.
        let gio = "[Default Applications]\ninode/directory=rusty.desktop\n\n[Added Associations]\ninode/directory=rusty.desktop;\n";
        assert!(!prefer_in_mimeapps(gio, false).unwrap().contains("inode/directory"));
        // Another one picked since stays.
        let since = on.replace("=rusty.desktop;nemo.desktop;thunar.desktop;", "=org.kde.dolphin.desktop;");
        assert_eq!(prefer_in_mimeapps(&since, false).unwrap(), own.replace("nemo.desktop;thunar.desktop;", "org.kde.dolphin.desktop;"));
        assert!(prefer_in_mimeapps("not a list", true).is_err(), "never overwrite what we can't read");
    }

    #[test]
    fn earlier_xfce_helper_comes_back() {
        let own = "WebBrowser=firefox\nFileManager=pcmanfm\n";
        let on = prefer_in_helpers(own, true);
        assert_eq!(on, "WebBrowser=firefox\nFileManager=rusty\nFileManagerBeforeRusty=pcmanfm\n");
        assert_eq!(prefer_in_helpers(&on, true), on, "switching on twice changes nothing");
        assert_eq!(prefer_in_helpers(&on, false), own);
        assert_eq!(prefer_in_helpers(&prefer_in_helpers("", true), false), "");
        // Another one picked since stays.
        assert_eq!(prefer_in_helpers(&on.replace("=rusty", "=Thunar"), false), "WebBrowser=firefox\nFileManager=Thunar\n");
    }

    #[test]
    fn portal_versions() {
        assert_eq!(parse_version("xdg-desktop-portal 1.20.3\n"), Some((1, 20, 3)));
        assert_eq!(parse_version("xdg-desktop-portal 1.22"), Some((1, 22, 0)));
        assert_eq!(parse_version("what"), None);
        assert!((1, 18, 4) < PORTAL_NEEDED && (1, 22, 0) > PORTAL_NEEDED);
    }
}
