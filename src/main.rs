//! Rusty — a flat, tile-based file manager for XFCE.

mod archive;
mod blocks;
mod dialog;
mod fileops;
mod integration;
mod settings;
mod style;
mod updates;
mod window;

use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

/// State shared by every window of the app.
pub struct Shared {
    pub settings: RefCell<settings::Settings>,
    /// Internal clipboard fallback: (uris, cut?)
    pub clip: RefCell<Option<(Vec<String>, bool)>>,
    pub provider: gtk::CssProvider,
    pub windows: RefCell<Vec<Rc<window::Win>>>,
}

thread_local! {
    pub static SHARED: Rc<Shared> = Rc::new(Shared {
        settings: RefCell::new(settings::Settings::load()),
        clip: RefCell::new(None),
        provider: gtk::CssProvider::new(),
        windows: RefCell::new(vec![]),
    });
}

pub fn shared() -> Rc<Shared> {
    SHARED.with(|s| s.clone())
}

/// Change the accent colour for every window, and remember it.
pub fn set_accent(accent: settings::Accent) {
    update_theme(|s| s.accent = accent);
}

/// Change light/dark/Aero mode for every window, and remember it.
pub fn set_mode(mode: settings::Mode) {
    update_theme(|s| s.mode = mode);
}

fn update_theme(change: impl FnOnce(&mut settings::Settings)) {
    let sh = shared();
    change(&mut sh.settings.borrow_mut());
    let s = sh.settings.borrow();
    style::apply(&sh.provider, &s.accent, s.mode);
    s.save();
}

pub fn new_window(app: &gtk::Application, folder: Option<gio::File>, select: Option<String>) {
    let win = window::Win::new(app, folder, select);
    win.window.present();
    let first = shared().windows.borrow().is_empty();
    shared().windows.borrow_mut().push(win.clone());
    if first {
        win.auto_check_updates();
    }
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

/// `rusty --update`: the menu's update, for a terminal (or a cron job).
fn update_from_terminal() -> glib::ExitCode {
    let current = env!("CARGO_PKG_VERSION");
    match updates::check() {
        updates::Check::Newer(rel) => {
            println!("Updating Rusty {current} to {}…", rel.version);
            match updates::install(&rel) {
                Ok(exe) => {
                    println!("Installed Rusty {} at {}. Restart Rusty to use it.", rel.version, exe.display());
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("rusty: {e}");
                    glib::ExitCode::FAILURE
                }
            }
        }
        updates::Check::UpToDate => {
            println!("Rusty {current} is the latest release.");
            glib::ExitCode::SUCCESS
        }
        updates::Check::NoReleases => {
            println!("No release has been published yet.");
            glib::ExitCode::SUCCESS
        }
        updates::Check::Failed(e) => {
            eprintln!("rusty: couldn't check for updates: {e}");
            glib::ExitCode::FAILURE
        }
    }
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id(integration::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.add_main_option("version", glib::Char::from(b'v'), glib::OptionFlags::NONE, glib::OptionArg::None, "Print the version and exit", None);
    app.add_main_option(
        "set-default",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Make Rusty the default file manager (xdg-mime and XFCE) and exit",
        None,
    );
    app.add_main_option(
        "unset-default",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Hand folders back to Thunar if Rusty is the default, and exit",
        None,
    );
    app.add_main_option(
        "update",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Install the latest release if it's newer, and exit",
        None,
    );
    app.connect_handle_local_options(|_, opts| {
        if opts.contains("version") {
            println!("rusty {}", env!("CARGO_PKG_VERSION"));
            return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
        }
        if opts.contains("update") {
            return std::ops::ControlFlow::Break(update_from_terminal());
        }
        let problems = if opts.contains("set-default") {
            integration::make_default()
        } else if opts.contains("unset-default") {
            integration::unset_default()
        } else {
            return std::ops::ControlFlow::Continue(()); // start the app
        };
        for p in &problems {
            eprintln!("rusty: {p}");
        }
        std::ops::ControlFlow::Break(if problems.is_empty() { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE })
    });

    app.connect_startup(|app| {
        let sh = shared();
        style::install(&sh.provider);
        blocks::write_textures();
        install_icon();
        {
            let s = sh.settings.borrow();
            style::apply(&sh.provider, &s.accent, s.mode);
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

    blocks::register_font();
    app.run()
}
