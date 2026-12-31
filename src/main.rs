//! Rusty — a flat, tile-based file manager for XFCE.

mod aero;
mod ai;
mod archive;
mod blocks;
mod chats;
mod dbus;
mod desktop;
mod dialog;
mod doughnut;
mod fileops;
mod integration;
mod launch;
mod markdown;
mod net;
mod packing;
mod pinball;
mod portal;
mod properties;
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
    /// Started as `rusty --daemon`: stay running without windows.
    pub static DAEMON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The daemon's own start activates the app once: that opens no window.
    static SKIP_ACTIVATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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

pub fn new_window(app: &gtk::Application, folder: Option<gio::File>, select: window::Select) {
    let win = window::Win::new(app, folder, select);
    win.window.present();
    let first = shared().windows.borrow().iter().all(|w| w.is_picker());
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

/// The command-line options, shown by `rusty --help`.
fn add_options(app: &gtk::Application) {
    app.add_main_option("version", glib::Char::from(b'v'), glib::OptionFlags::NONE, glib::OptionArg::None, "Print the version and exit", None);
    app.add_main_option(
        "set-default",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Make Rusty the default file manager, and exit",
        None,
    );
    app.add_main_option(
        "unset-default",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Give folders back to your previous file manager, and exit",
        None,
    );
    app.add_main_option(
        "set-file-dialogs",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Use Rusty for other apps' open and save dialogs, and exit",
        None,
    );
    app.add_main_option(
        "unset-file-dialogs",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Give other apps their usual open and save dialogs back, and exit",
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
    app.add_main_option(
        "daemon",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Keep running in the background, ready to open folders (started at login)",
        None,
    );
}

/// Options that do their job and exit, or `--daemon`; anything else starts the app.
fn handle_options(app: &gtk::Application, opts: &glib::VariantDict) -> std::ops::ControlFlow<glib::ExitCode> {
    if opts.contains("daemon") {
        DAEMON.set(true);
        SKIP_ACTIVATE.set(true);
        if app.register(gio::Cancellable::NONE).is_err() || app.is_remote() {
            // Rusty is already running; nothing to do.
            return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
        }
        std::mem::forget(app.hold());
        return std::ops::ControlFlow::Continue(());
    }
    if opts.contains("version") {
        println!("rusty {}", env!("CARGO_PKG_VERSION"));
        return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
    }
    if opts.contains("update") {
        return std::ops::ControlFlow::Break(update_from_terminal());
    }
    let problems = if opts.contains("set-default") {
        let problems = integration::make_default();
        integration::start_serving(SERVE_ACTION);
        problems
    } else if opts.contains("unset-default") {
        integration::unset_default()
    } else if opts.contains("set-file-dialogs") {
        integration::set_file_dialogs(true, SERVE_DIALOGS_ACTION)
    } else if opts.contains("unset-file-dialogs") {
        integration::set_file_dialogs(false, SERVE_DIALOGS_ACTION)
    } else {
        return std::ops::ControlFlow::Continue(()); // start the app
    };
    for p in &problems {
        eprintln!("rusty: {p}");
    }
    std::ops::ControlFlow::Break(if problems.is_empty() { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE })
}

const SERVE_ACTION: &str = "serve-file-manager";
pub const SERVE_DIALOGS_ACTION: &str = "serve-file-dialogs";

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id(integration::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    add_options(&app);
    // D-Bus activation (`--gapplication-service`, for org.freedesktop.FileManager1):
    // give the method call time to arrive before an idle service exits.
    if std::env::args().any(|a| a == "--gapplication-service") {
        app.set_inactivity_timeout(10_000);
    }
    app.connect_handle_local_options(handle_options);

    app.connect_startup(|app| {
        let sh = shared();
        style::install(&sh.provider);
        blocks::write_textures();
        aero::write_background();
        packing::write_textures();
        pinball::write_textures();
        doughnut::write_textures();
        install_icon();
        {
            let s = sh.settings.borrow();
            style::apply(&sh.provider, &s.accent, s.mode);
        }
        window::register_app_actions(app);
        if integration::is_default() {
            integration::refresh_service_files();
            dbus::serve(app);
        }
        // `rusty --set-default` asks a running Rusty to start serving
        // "Show in folder" now, rather than at its next start.
        let serve = gio::SimpleAction::new(SERVE_ACTION, None);
        serve.connect_activate(glib::clone!(#[weak] app, move |_, _| {
            if integration::is_default() {
                dbus::serve(&app);
            }
        }));
        app.add_action(&serve);
        if integration::has_file_dialogs() {
            if let Err(e) = integration::write_dialog_files() {
                eprintln!("rusty: {e}");
            }
            portal::serve(app);
        }
        let serve = gio::SimpleAction::new(SERVE_DIALOGS_ACTION, None);
        serve.connect_activate(glib::clone!(#[weak] app, move |_, _| {
            if integration::has_file_dialogs() {
                portal::serve(&app);
            }
        }));
        app.add_action(&serve);
    });

    app.connect_activate(|app| {
        if SKIP_ACTIVATE.replace(false) {
            return;
        }
        new_window(app, None, window::Select::none())
    });

    // `rusty PATH|URI ...` (what desktops run for "open folder").
    app.connect_open(|app, files, _hint| {
        SKIP_ACTIVATE.set(false);
        for f in files {
            let ty = f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
            if ty == gio::FileType::Regular {
                // A file: show its folder with the file selected.
                let name = f.basename().map(|b| b.to_string_lossy().into_owned());
                new_window(app, f.parent(), name.map(window::Select::one).unwrap_or_else(window::Select::none));
            } else {
                new_window(app, Some(f.clone()), window::Select::none());
            }
        }
    });

    blocks::register_font();
    pinball::register_font();
    app.run()
}
