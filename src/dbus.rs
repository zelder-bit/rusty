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
/// if it got there first our request waits in the queue until Thunar exits.
/// An idle Thunar daemon holding it is asked to step aside, now and whenever
/// one takes the name later (XFCE starts one on demand, for the desktop or
/// the panel), so "Show in folder" keeps coming to Rusty.
pub fn serve(app: &gtk::Application) {
    thread_local!(static SERVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if SERVING.replace(true) {
        return;
    }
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
    // Whenever someone else ends up owning the name, see if it is an idle
    // Thunar we can ask to quit; we are queued behind it and take over.
    let me = conn.unique_name().map(|n| n.to_string());
    // Lives as long as the app (and its connection): never unsubscribed.
    let watch = conn.subscribe_to_signal(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        Some(NAME),
        gio::DBusSignalFlags::NONE,
        move |sig| {
            let new_owner = sig.parameters.try_child_get::<String>(2).ok().flatten().unwrap_or_default();
            if !new_owner.is_empty() && Some(&new_owner) != me.as_ref() {
                quit_idle_thunar(sig.connection);
            }
        },
    );
    std::mem::forget(watch.downgrade());
    // Thunar allows no replacement, so behind it we are queued and get the
    // name once it exits.
    request_name(&conn, NAME, glib::clone!(#[strong] conn, move |queued| {
        if queued {
            quit_idle_thunar(&conn);
        }
    }));
}

/// Ask for a well-known bus name; `done` hears whether we are queued behind
/// another owner. RequestName directly rather than g_bus_own_name: gio-rs
/// panics when that reports a lost name with no connection (as the app
/// exits). The bus drops the name when the process does. Flag 2 replaces an
/// owner that allows it (reply 2: it doesn't, we are queued). We don't allow
/// replacement ourselves, so a program started later can't take the name.
pub fn request_name(conn: &gio::DBusConnection, name: &str, done: impl FnOnce(bool) + 'static) {
    conn.call(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(name, 2u32).to_variant()),
        Some(glib::VariantTy::new("(u)").unwrap()),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        move |reply| done(reply.is_ok_and(|r| r.child_get::<u32>(0) == 2)),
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
