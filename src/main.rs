//! Rusty — a flat, tile-based file manager for XFCE.

mod archive;
mod dialog;
mod fileops;
mod integration;
mod style;
mod window;

use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

/// State shared by every window of the app.
pub struct Shared {
    pub settings: RefCell<integration::Settings>,
    /// Internal clipboard fallback: (uris, cut?)
    pub clip: RefCell<Option<(Vec<String>, bool)>>,
    pub provider: gtk::CssProvider,
    pub windows: RefCell<Vec<Rc<window::Win>>>,
}

thread_local! {
    pub static SHARED: Rc<Shared> = Rc::new(Shared {
        settings: RefCell::new(integration::Settings::load()),
        clip: RefCell::new(None),
        provider: gtk::CssProvider::new(),
        windows: RefCell::new(vec![]),
    });
}

pub fn shared() -> Rc<Shared> {
    SHARED.with(|s| s.clone())
}

pub fn set_theme(accent: Option<&str>, mode: Option<&str>) {
    let sh = shared();
    {
        let mut s = sh.settings.borrow_mut();
        if let Some(a) = accent {
            s.accent = a.to_string();
        }
        if let Some(m) = mode {
            s.mode = m.to_string();
        }
    }
    let s = sh.settings.borrow();
    style::apply(&sh.provider, &s.accent, &s.mode);
    s.save();
}

pub fn new_window(app: &gtk::Application, folder: Option<gio::File>, select: Option<String>) {
    let win = window::Win::new(app, folder, select);
    win.window.present();
    shared().windows.borrow_mut().push(win);
}

const ICON_SVG: &[u8] = include_bytes!("../data/icons/rusty.svg");

/// Make the "rusty" icon available even when running uninstalled
/// (install.sh also puts it in the hicolor theme for menus and panels).
fn install_icon() {
    let base = glib::user_cache_dir().join("rusty").join("icons");
    let dir = base.join("hicolor").join("scalable").join("apps");
    let file = dir.join("rusty.svg");
    if std::fs::read(&file).ok().as_deref() != Some(ICON_SVG) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&file, ICON_SVG);
    }
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::IconTheme::for_display(&display).add_search_path(&base);
    }
    gtk::Window::set_default_icon_name("rusty");
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id(integration::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_startup(|app| {
        let sh = shared();
        style::install(&sh.provider);
        install_icon();
        {
            let s = sh.settings.borrow();
            style::apply(&sh.provider, &s.accent, &s.mode);
        }
        window::register_app_actions(app);
    });

    app.connect_activate(|app| new_window(app, None, None));

    // `rusty PATH|URI ...` (this is what XFCE runs for "open folder").
    app.connect_open(|app, files, _hint| {
        for f in files {
            let ty = f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
            if ty == gio::FileType::Regular {
                // A file: show its folder with the file selected.
                let name = f.basename().map(|b| b.to_string_lossy().into_owned());
                new_window(app, f.parent(), name);
            } else {
                new_window(app, Some(f.clone()), None);
            }
        }
    });

    app.run()
}
