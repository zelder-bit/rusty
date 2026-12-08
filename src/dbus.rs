//! `org.freedesktop.FileManager1`: the D-Bus interface browsers and other
//! apps use for "Show in folder" / "Open containing folder". Firefox,
//! Chromium and the xdg-desktop-portal (snap and Flatpak apps) call it
//! instead of looking up the default folder handler, so without it they
//! keep opening Thunar even when Rusty is the default file manager.

use crate::window::Select;
use gtk::{gio, glib, prelude::*};
use std::collections::{BTreeMap, HashSet};

pub const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";

const XML: &str = r#"
<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItems">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItemProperties">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
  </interface>
</node>
"#;

/// Serve FileManager1 on the app's session-bus connection and ask for the
/// well-known name. Thunar takes the name without allowing replacement, so
/// if it got there first our request waits in the queue until Thunar exits;
/// `quit_thunar` (the login daemon) asks an idle Thunar daemon to step aside.
pub fn serve(app: &gtk::Application, quit_thunar: bool) {
    let Some(conn) = app.dbus_connection() else { return };
    let info = match gio::DBusNodeInfo::for_xml(XML) {
        Ok(node) => node.lookup_interface(NAME),
        Err(_) => None,
    };
    let Some(iface) = info else { return };
    let weak = app.downgrade();
    let registered = conn
        .register_object(PATH, &iface)
        .method_call(move |_conn, _sender, _path, _iface, method, params, invocation| {
            let uris: Vec<String> = params.try_child_get(0).ok().flatten().unwrap_or_default();
            // Answer first: callers (Firefox) wait on the reply.
            invocation.return_value(None);
            let Some(app) = weak.upgrade() else { return };
            match method {
                "ShowFolders" => show_folders(&app, &uris),
                // ShowItems, and ShowItemProperties (Rusty has no properties dialog).
                _ => show_items(&app, &uris),
            }
        })
        .build();
    if registered.is_err() {
        return;
    }
    // RequestName directly rather than g_bus_own_name: gio-rs panics when
    // that reports a lost name with no connection (as the app exits). The bus
    // drops the name when the process does. Flags: allow replacement (1) and
    // replace the current owner (2); Thunar allows no replacement, so behind
    // it we are queued (reply 2) and get the name once it exits.
    conn.call(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(NAME, 3u32).to_variant()),
        Some(glib::VariantTy::new("(u)").unwrap()),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        glib::clone!(#[strong] conn, move |reply| {
            let queued = reply.is_ok_and(|r| r.child_get::<u32>(0) == 2);
            if queued && quit_thunar {
                quit_idle_thunar(&conn);
            }
        }),
    );
}

fn show_folders(app: &gtk::Application, uris: &[String]) {
    for uri in uris {
        crate::new_window(app, Some(gio::File::for_uri(uri)), Select::none());
    }
}

/// One window per folder, with that folder's items selected.
fn show_items(app: &gtk::Application, uris: &[String]) {
    let mut by_folder: BTreeMap<String, (gio::File, HashSet<String>)> = BTreeMap::new();
    for uri in uris {
        let f = gio::File::for_uri(uri);
        let (Some(parent), Some(name)) = (f.parent(), f.basename()) else {
            crate::new_window(app, Some(f), Select::none());
            continue;
        };
        by_folder
            .entry(parent.uri().to_string())
            .or_insert_with(|| (parent, HashSet::new()))
            .1
            .insert(name.to_string_lossy().into_owned());
    }
    for (_, (folder, names)) in by_folder {
        crate::new_window(app, Some(folder), Select::Names(names));
    }
}

/// If the name's current owner is a Thunar started with `--daemon` or by
/// D-Bus activation (`--gapplication-service`), ask it to quit so the name
/// passes to us. That is what XFCE's default session starts at login.
pub fn quit_idle_thunar(conn: &gio::DBusConnection) {
    let Some(pid) = owner_pid(conn, NAME) else { return };
    let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return };
    let args: Vec<String> = cmdline.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let is_thunar = args
        .first()
        .and_then(|a| a.rsplit('/').next())
        .is_some_and(|exe| exe.eq_ignore_ascii_case("thunar"));
    let headless = args.iter().any(|a| a == "--daemon" || a == "--gapplication-service");
    if is_thunar && headless {
        let exe = args[0].clone();
        if let Ok(mut child) = std::process::Command::new(exe).arg("--quit").spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
}

fn owner_pid(conn: &gio::DBusConnection, name: &str) -> Option<u32> {
    let reply = conn
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            Some(&(name,).to_variant()),
            Some(glib::VariantTy::new("(u)").unwrap()),
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    reply.child_get::<u32>(0).into()
}
