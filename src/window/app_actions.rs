//! App-wide actions (`app.*`), the settings they keep, and keyboard accelerators.

use super::{Win, all_windows};
use crate::settings::SortKey;
use crate::shared;

use gtk::{gio, glib, prelude::*};

/// A stateful app action whose state lives in the shared settings. Changing
/// it saves the settings and refreshes every window.
fn settings_action(
    app: &gtk::Application,
    name: &str,
    param: Option<&glib::VariantTy>,
    state: glib::Variant,
    apply: impl Fn(&glib::Variant) -> bool + 'static,
    refresh: fn(&Win),
) {
    let a = gio::SimpleAction::new_stateful(name, param, &state);
    a.connect_change_state(move |a, v| {
        let Some(v) = v else { return };
        if !apply(v) {
            return;
        }
        a.set_state(v);
        shared().settings.borrow().save();
        for w in all_windows() {
            refresh(&w);
        }
    });
    app.add_action(&a);
}

/// Toolbar sort button: a new key starts descending, the active key flips.
/// Keeps the menu's `app.sort` / `app.sort-reverse` states in step.
pub(super) fn sort_by(app: &gtk::Application, key: SortKey) {
    let rev = {
        let sh = shared();
        let mut s = sh.settings.borrow_mut();
        let rev = if s.sort == key { !s.sort_reverse } else { true };
        s.sort = key;
        s.sort_reverse = rev;
        s.save();
        rev
    };
    let set = |name: &str, v: glib::Variant| {
        if let Some(a) = app.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            a.set_state(&v);
        }
    };
    set("sort", key.id().to_variant());
    set("sort-reverse", rev.to_variant());
    for w in all_windows() {
        w.resort();
    }
}

pub fn register_app_actions(app: &gtk::Application) {
    let about = gio::SimpleAction::new("about", None);
    let a = app.clone();
    about.connect_activate(move |_, _| {
        let d = gtk::AboutDialog::builder()
            .program_name("Rusty")
            .version(env!("CARGO_PKG_VERSION"))
            .comments("A flat, tile-based file manager for XFCE")
            .logo_icon_name("rusty")
            .license_type(gtk::License::MitX11)
            .modal(true)
            .build();
        if let Some(w) = a.active_window() {
            d.set_transient_for(Some(&w));
        }
        d.present();
    });
    app.add_action(&about);

    let quit = gio::SimpleAction::new("quit", None);
    let a = app.clone();
    quit.connect_activate(move |_, _| {
        // Ctrl+Q in another app's file dialog only closes the dialog.
        let active = a.active_window();
        if let Some(p) = all_windows().iter().find(|w| w.pick.is_some() && Some(w.window.upcast_ref()) == active.as_ref()) {
            p.window.close();
            return;
        }
        for w in a.windows() {
            w.close();
        }
    });
    app.add_action(&quit);

    let (hidden, sort, rev, auto_update) = {
        let sh = shared();
        let s = sh.settings.borrow();
        (s.show_hidden, s.sort, s.sort_reverse, s.auto_update_check)
    };
    settings_action(
        app,
        "auto-update-check",
        None,
        auto_update.to_variant(),
        |v| {
            let Some(b) = v.get::<bool>() else { return false };
            shared().settings.borrow_mut().auto_update_check = b;
            true
        },
        |_| {},
    );
    settings_action(
        app,
        "show-hidden",
        None,
        hidden.to_variant(),
        |v| {
            let Some(b) = v.get::<bool>() else { return false };
            shared().settings.borrow_mut().show_hidden = b;
            true
        },
        Win::refilter,
    );
    settings_action(
        app,
        "sort",
        Some(glib::VariantTy::STRING),
        sort.id().to_variant(),
        |v| {
            let Some(id) = v.get::<String>() else { return false };
            shared().settings.borrow_mut().sort = SortKey::from_id(&id);
            true
        },
        Win::resort,
    );
    settings_action(
        app,
        "sort-reverse",
        None,
        rev.to_variant(),
        |v| {
            let Some(b) = v.get::<bool>() else { return false };
            shared().settings.borrow_mut().sort_reverse = b;
            true
        },
        Win::resort,
    );

    for (action, accels) in [
        ("win.back", &["<Alt>Left"][..]),
        ("win.forward", &["<Alt>Right"]),
        ("win.up", &["<Alt>Up"]),
        ("win.home", &["<Alt>Home"]),
        ("win.location", &["<Control>l"]),
        ("win.search", &["<Control>f"]),
        ("win.new-window", &["<Control>n"]),
        ("win.new-folder", &["<Control><Shift>n"]),
        ("app.show-hidden", &["<Control>h"]),
        ("win.reload", &["F5", "<Control>r"]),
        ("win.view-tiles", &["<Control>1"]),
        ("win.view-list", &["<Control>2"]),
        ("win.bookmark", &["<Control>d"]),
        ("win.open-terminal", &["F4"]),
        ("win.recent-chats", &["<Control><Shift>a"]),
        ("win.rename", &["F2"]),
        ("win.close", &["<Control>w"]),
        ("app.quit", &["<Control>q"]),
    ] {
        app.set_accels_for_action(action, accels);
    }
}
