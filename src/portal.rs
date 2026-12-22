//! `org.freedesktop.impl.portal.FileChooser`: the open and save dialogs of
//! other apps. They ask xdg-desktop-portal for a file, and with "Use Rusty
//! for other apps' file dialogs" switched on (see `integration.rs`) it asks
//! Rusty, which answers with a picker window (`window/picker.rs`).

use crate::window::Win;
use crate::window::picker::{Choice, Filter, Picked, Request, What, file_uri};

use gtk::{gdk, gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, c_int, c_ulong, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const NAME: &str = "org.freedesktop.impl.portal.desktop.rusty";
pub const INTERFACE: &str = "org.freedesktop.impl.portal.FileChooser";
const PATH: &str = "/org/freedesktop/portal/desktop";

const XML: &str = r#"
<node>
  <interface name="org.freedesktop.impl.portal.FileChooser">
    <method name="OpenFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFile">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="SaveFiles">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="title" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
</node>
"#;

fn interface(name: &str) -> Option<gio::DBusInterfaceInfo> {
    gio::DBusNodeInfo::for_xml(XML).ok()?.lookup_interface(name)
}

/// Answer file dialog requests on the app's session-bus connection.
pub fn serve(app: &gtk::Application) {
    thread_local!(static SERVING: Cell<bool> = const { Cell::new(false) });
    if SERVING.replace(true) {
        return;
    }
    let (Some(conn), Some(iface)) = (app.dbus_connection(), interface(INTERFACE)) else { return };
    let weak = app.downgrade();
    let registered = conn
        .register_object(PATH, &iface)
        .method_call(move |conn, _sender, _path, _iface, method, params, invocation| {
            let args = params.get::<(glib::variant::ObjectPath, String, String, String, glib::VariantDict)>();
            let (Some(app), Some((handle, _app_id, parent, title, options))) = (weak.upgrade(), args) else {
                invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Not a file dialog request");
                return;
            };
            let Some(files) = files(&options) else {
                invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Not a file name");
                return;
            };
            open(&app, conn, handle.as_str(), &parent, request(method, title, &options), files, invocation);
        })
        .build();
    if registered.is_ok() {
        crate::dbus::request_name(&conn, NAME, |_| {});
    }
}

/// Show the picker and answer `invocation` when it closes.
fn open(
    app: &gtk::Application,
    conn: gio::DBusConnection,
    handle: &str,
    parent: &str,
    req: Request,
    files: Vec<PathBuf>,
    invocation: gio::DBusMethodInvocation,
) {
    // The portal calls Close on `handle` when the app gives up waiting.
    let closer: Rc<Cell<Option<gio::RegistrationId>>> = Rc::default();
    let done = glib::clone!(#[strong] conn, #[strong] closer, move |picked: Option<Picked>| {
        if let Some(id) = closer.take() {
            let _ = conn.unregister_object(id);
        }
        invocation.return_value(Some(&reply(picked, &files)));
    });
    let win = Win::open_picker(app, req, done);

    if let Some(iface) = interface("org.freedesktop.impl.portal.Request") {
        let w = RefCell::new(Rc::downgrade(&win));
        let registered = conn
            .register_object(handle, &iface)
            .method_call(move |_, _, _, _, _, _, invocation| {
                invocation.return_value(None);
                if let Some(win) = w.borrow().upgrade() {
                    win.window.close();
                }
            })
            .build();
        closer.set(registered.ok());
    }

    // Its own group, so being modal doesn't freeze Rusty's other windows.
    gtk::WindowGroup::new().add_window(&win.window);
    // Without a parent, being modal would put it above those windows instead.
    if let Some(xid) = parse_x11_parent(parent) {
        win.window.set_modal(true);
        win.window.connect_realize(move |w| set_x11_parent(w, xid));
    }
    win.window.present();
}

/// Read the portal's options; anything missing or malformed is left out.
fn request(method: &str, title: String, options: &glib::VariantDict) -> Request {
    let flag = |key: &str| options.lookup::<bool>(key).ok().flatten().unwrap_or(false);
    let text = |key: &str| options.lookup::<String>(key).ok().flatten().unwrap_or_default();
    let path = |key: &str| options.lookup::<Vec<u8>>(key).ok().flatten().and_then(|b| path_from(&b));
    let what = match method {
        "SaveFile" => What::Save,
        // SaveFiles: the names are fixed, only the folder is asked for.
        "SaveFiles" => What::Folder,
        _ if flag("directory") => What::Folder,
        _ => What::Files,
    };

    let mut filters: Vec<Filter> = options.lookup("filters").ok().flatten().unwrap_or_default();
    let current: Option<Filter> = options.lookup("current_filter").ok().flatten();
    let filter = match current {
        Some(c) => filters.iter().position(|f| *f == c).unwrap_or_else(|| {
            filters.push(c);
            filters.len() - 1
        }),
        None => 0,
    };

    // The file being saved again gives both the folder and the name.
    let file = path("current_file");
    let name = match &file {
        Some(f) if what == What::Save => f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        // Only the name: the folder is the one the picker shows.
        _ => Path::new(&text("current_name")).file_name().unwrap_or_default().to_string_lossy().into_owned(),
    };
    let folder = file.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| path("current_folder"));
    Request {
        what,
        multiple: method == "OpenFile" && flag("multiple"),
        title,
        accept: text("accept_label"),
        folder: folder.filter(|f| f.is_dir()).map(gio::File::for_path),
        name,
        filters,
        filter,
        choices: options.lookup::<Vec<Choice>>("choices").ok().flatten().unwrap_or_default(),
    }
}

/// SaveFiles' names, without any folders an app might put in them. None if
/// one isn't a name: the answer has to match the app's list one to one.
fn files(options: &glib::VariantDict) -> Option<Vec<PathBuf>> {
    let names = options.lookup::<Vec<Vec<u8>>>("files").ok().flatten().unwrap_or_default();
    names.iter().map(|b| path_from(b)?.file_name().map(PathBuf::from)).collect()
}

/// A path sent as bytes, normally ending in a NUL.
fn path_from(bytes: &[u8]) -> Option<PathBuf> {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

/// The method's return value, `(ua{sv})`: 0 and the choice, or 1 for cancelled.
fn reply(picked: Option<Picked>, files: &[PathBuf]) -> glib::Variant {
    let mut results: HashMap<&str, glib::Variant> = HashMap::new();
    let Some(mut p) = picked else { return (1u32, results).to_variant() };
    if !files.is_empty() {
        let Ok((folder, _)) = glib::filename_from_uri(&p.uris[0]) else { return (1u32, results).to_variant() };
        p.uris = free_names(&folder, files).iter().filter_map(|f| file_uri(f)).collect();
    }
    results.insert("uris", p.uris.to_variant());
    results.insert("choices", p.choices.to_variant());
    results.insert("writable", true.to_variant());
    if let Some(f) = p.filter {
        results.insert("current_filter", f.to_variant());
    }
    (0u32, results).to_variant()
}

/// Where to save each of `names` in `folder`: "a (2).txt" if "a.txt" is there
/// already or comes earlier in the list.
fn free_names(folder: &Path, names: &[PathBuf]) -> Vec<PathBuf> {
    let mut taken = HashSet::new();
    let mut free = |name: &PathBuf| {
        let name = name.to_string_lossy();
        let (stem, ext) = crate::fileops::split_ext(&name);
        let mut path = folder.join(&*name);
        let mut n = 2;
        while path.symlink_metadata().is_ok() || !taken.insert(path.clone()) {
            path = folder.join(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        path
    };
    names.iter().map(&mut free).collect()
}

// shortcut: X11 parents only ("x11:HEX"); add "wayland:HANDLE" (xdg-foreign) if Rusty targets Wayland desktops
fn parse_x11_parent(handle: &str) -> Option<c_ulong> {
    c_ulong::from_str_radix(handle.strip_prefix("x11:")?, 16).ok().filter(|x| *x != 0)
}

// GTK 4 has no call for a parent window that belongs to another app. The
// first two are in libgtk-4 already; libX11 is one of its own dependencies.
#[link(name = "X11")]
unsafe extern "C" {
    fn gdk_x11_display_get_xdisplay(display: *mut gdk::ffi::GdkDisplay) -> *mut c_void;
    fn gdk_x11_surface_get_xid(surface: *mut gdk::ffi::GdkSurface) -> c_ulong;
    fn XSetTransientForHint(display: *mut c_void, window: c_ulong, parent: c_ulong) -> c_int;
}

/// Keep `win` above the other app's window `parent`. Call once realized.
fn set_x11_parent(win: &gtk::ApplicationWindow, parent: c_ulong) {
    use glib::translate::ToGlibPtr;
    let Some(surface) = win.surface() else { return };
    let display = surface.display();
    if display.type_().name() != "GdkX11Display" {
        return;
    }
    // SAFETY: both objects are alive and, as just checked, X11 ones. The hint
    // is only stored as a property, so a stale `parent` is harmless.
    unsafe {
        let xdisplay = gdk_x11_display_get_xdisplay(display.to_glib_none().0);
        XSetTransientForHint(xdisplay, gdk_x11_surface_get_xid(surface.to_glib_none().0), parent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_requests() {
        let images: Filter = ("Images".into(), vec![(0, "*.png".into())]);
        let text: Filter = ("Text".into(), vec![(1, "text/plain".into())]);
        let o = glib::VariantDict::new(None);
        o.insert("multiple", true);
        o.insert("accept_label", "_Attach");
        o.insert("current_folder", b"/tmp\0".to_vec());
        o.insert("filters", vec![images.clone(), text.clone()]);
        o.insert("current_filter", text.clone());
        let r = request("OpenFile", "Pick".into(), &o);
        assert_eq!((r.what, r.multiple, r.title.as_str(), r.accept.as_str()), (What::Files, true, "Pick", "_Attach"));
        assert_eq!(r.folder.unwrap().path().unwrap(), Path::new("/tmp"));
        assert_eq!((r.filters.len(), r.filter), (2, 1));

        // A filter that isn't in the list is added to it; wrong types are ignored.
        let o = glib::VariantDict::new(None);
        o.insert("directory", "yes");
        o.insert("current_filter", images);
        o.insert("current_file", b"/tmp/old.txt\0".to_vec());
        let r = request("SaveFile", String::new(), &o);
        assert_eq!((r.what, r.name.as_str(), r.filters.len(), r.filter), (What::Save, "old.txt", 1, 0));
        assert_eq!(request("OpenFile", String::new(), &o).what, What::Files);
        o.insert("directory", true);
        assert_eq!(request("OpenFile", String::new(), &o).what, What::Folder);

        // A suggested name can't lead out of the folder shown.
        for name in ["../.config/x.desktop", "/etc/x.desktop", "a.pdf    /../../x.desktop"] {
            let o = glib::VariantDict::new(None);
            o.insert("current_name", name);
            assert_eq!(request("SaveFile", String::new(), &o).name, "x.desktop");
        }
    }

    #[test]
    fn save_files_stay_in_the_chosen_folder() {
        let o = glib::VariantDict::new(None);
        o.insert("files", vec![b"a.txt\0".to_vec(), b"../../etc/b.txt\0".to_vec(), b"x/a.txt\0".to_vec()]);
        let names = files(&o).unwrap();
        assert_eq!(names, [Path::new("a.txt"), Path::new("b.txt"), Path::new("a.txt")]);
        let picked = Picked { uris: vec!["file:///nowhere".into()], filter: None, choices: vec![] };
        let r = reply(Some(picked), &names);
        let (code, results) = r.get::<(u32, HashMap<String, glib::Variant>)>().unwrap();
        assert_eq!(code, 0);
        assert_eq!(results["uris"].get::<Vec<String>>().unwrap(), [
            "file:///nowhere/a.txt",
            "file:///nowhere/b.txt",
            "file:///nowhere/a%20(2).txt"
        ]);
        o.insert("files", vec![b"a.txt\0".to_vec(), b"..\0".to_vec()]);
        assert_eq!(files(&o), None);
        assert_eq!(r.type_().as_str(), "(ua{sv})");
        assert_eq!(reply(None, &[]).type_().as_str(), "(ua{sv})");
    }

    #[test]
    fn reads_parent_windows() {
        assert_eq!(parse_x11_parent("x11:1c0000b"), Some(0x1c0000b));
        for none in ["", "x11:", "x11:0", "x11:zz", "wayland:abc"] {
            assert_eq!(parse_x11_parent(none), None);
        }
    }
}
