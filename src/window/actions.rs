//! Window actions (`win.*`), app-wide actions (`app.*`) and keyboard shortcuts.

use super::{Select, Win, all_windows, file_name, plural};
use crate::archive::{self, Format};
use crate::dialog::{self, DialogSpec};
use crate::fileops;
use crate::integration;
use crate::settings::{SortKey, View};
use crate::updates::{self, Check};
use crate::{new_window, shared};

use gtk::{gio, glib, prelude::*};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

const SHORTCUTS: &str = "Enter  open    ·    Backspace / Alt+Up  parent folder\n\
Alt+Left / Alt+Right  back / forward (mouse side buttons too)\n\
Ctrl+L  type a location    ·    Ctrl+F or just start typing  filter\n\
Ctrl+Enter in the filter  search with AI\n\
Ctrl+C / Ctrl+X / Ctrl+V  copy / cut / paste\n\
F2  rename    ·    Delete  trash    ·    Shift+Delete  delete\n\
Ctrl+Shift+N  new folder    ·    Ctrl+N  new window    ·    Ctrl+W  close\n\
Ctrl+H  hidden files    ·    Ctrl+1 / Ctrl+2  tiles / details\n\
Ctrl+D  pin folder to pane    ·    F4  terminal here    ·    F5  reload\n\
Ctrl+Shift+A  recent chats (files your coding agents touched)";

/// Keys handled only while the file view has focus, so they don't steal
/// Ctrl+C / Delete / Backspace from the location and search entries.
const VIEW_SHORTCUTS: &[(&str, &str)] = &[
    ("<Control>c", "win.copy"),
    ("<Control>x", "win.cut"),
    ("<Control>v", "win.paste"),
    ("Delete", "win.trash"),
    ("KP_Delete", "win.trash"),
    ("<Shift>Delete", "win.delete"),
    ("<Shift>KP_Delete", "win.delete"),
    ("BackSpace", "win.up"),
];

impl Win {
    pub(super) fn add_act(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Win>) + 'static) {
        let a = gio::SimpleAction::new(name, None);
        let w = self.weak();
        a.connect_activate(move |_, _| {
            if let Some(s) = w.upgrade() {
                f(&s);
            }
        });
        self.window.add_action(&a);
    }

    pub(super) fn add_string_act(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Win>, String) + 'static) {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let w = self.weak();
        a.connect_activate(move |_, p| {
            let (Some(s), Some(v)) = (w.upgrade(), p.and_then(|p| p.get::<String>())) else { return };
            f(&s, v);
        });
        self.window.add_action(&a);
    }

    pub(super) fn init_actions(self: &Rc<Self>) {
        self.add_act("back", |s| s.go_back());
        self.add_act("forward", |s| s.go_forward());
        self.add_act("up", |s| s.go_up());
        self.add_act("reload", |s| s.load(Select::Keep));
        self.add_act("close", |s| s.window.close());
        self.add_act("location", |s| {
            s.loc_entry.set_text(&s.cur().parse_name());
            s.crumb_stack.set_visible_child_name("entry");
            s.loc_entry.grab_focus();
        });
        self.add_act("search", |s| s.btn_search.set_active(!s.btn_search.is_active()));
        self.add_act("recent-chats", |s| {
            if crate::chats::any_available() {
                s.toggle_chats();
            } else {
                s.show_banner("No Claude Code or OpenCode chats found on this computer", true);
            }
        });
        self.add_act("new-window", |s| new_window(&s.app, Some(s.cur()), Select::none()));
        self.add_act("new-folder", |s| s.act_new_folder());
        self.add_act("open", |s| s.act_open());
        self.add_act("open-new-window", |s| {
            for it in s.selected_items().into_iter().filter(|i| i.is_dir) {
                new_window(&s.app, Some(it.location()), Select::none());
            }
        });
        self.add_act("open-terminal", |s| s.open_terminal(&s.cur()));
        self.add_act("open-terminal-selected", |s| {
            if let Some(it) = s.selected_items().first() {
                s.open_terminal(&it.location());
            }
        });
        self.add_act("copy", |s| s.act_clip(false));
        self.add_act("cut", |s| s.act_clip(true));
        self.add_act("paste", |s| s.act_paste(s.cur()));
        self.add_act("paste-into", |s| {
            if let Some(it) = s.selected_items().first() {
                s.act_paste(it.location());
            }
        });
        self.add_act("copy-path", |s| {
            let text: Vec<String> = s.selected_items().iter().map(|i| i.file().parse_name().to_string()).collect();
            s.window.clipboard().set_text(&text.join("\n"));
            s.show_banner("Path copied", false);
        });
        self.add_act("rename", |s| s.act_rename());
        self.add_act("trash", |s| s.act_trash());
        self.add_act("delete", |s| s.act_delete());
        self.add_act("restore", |s| {
            let pairs: Vec<(String, PathBuf)> = s
                .selected_items()
                .into_iter()
                .filter_map(|i| i.orig_path.clone().map(|o| (i.uri.clone(), o)))
                .collect();
            if !pairs.is_empty() {
                let msg = format!("Restored {}", plural(pairs.len(), "item"));
                s.run_op(move || fileops::restore(pairs), msg, Select::none());
            }
        });
        self.add_act("empty-trash", |s| {
            let w = s.weak();
            dialog::show(
                &s.window,
                DialogSpec {
                    title: "Empty the Trash?",
                    body: Some("Everything in the Trash will be deleted permanently."),
                    ok_label: "Empty Trash",
                    ok_style: "destructive",
                    ..Default::default()
                },
                move |_| {
                    if let Some(s) = w.upgrade() {
                        s.run_op(fileops::empty_trash, "Trash emptied".into(), Select::none());
                    }
                },
            );
        });
        self.add_act("select-all", |s| {
            s.selection.select_all();
        });
        self.add_act("bookmark", |s| s.act_bookmark(&s.cur()));
        self.add_act("bookmark-selected", |s| {
            if let Some(it) = s.selected_items().first() {
                s.act_bookmark(&it.location());
            }
        });
        self.add_act("view-tiles", |s| s.apply_view(View::Tiles));
        self.add_act("view-list", |s| s.apply_view(View::List));
        self.add_act("shortcuts", |s| {
            dialog::show(
                &s.window,
                DialogSpec {
                    title: "Keyboard shortcuts",
                    body: Some(SHORTCUTS),
                    ok_label: "Got it",
                    show_cancel: false,
                    ..Default::default()
                },
                |_| {},
            );
        });
        self.add_act("check-updates", |s| s.act_check_updates());
        self.add_act("extract", |s| s.act_extract());
        self.add_string_act("compress", |s, id| {
            if let Some(fmt) = Format::from_id(&id) {
                s.act_compress(fmt);
            }
        });
        self.add_string_act("open-with", |s, id| {
            let Some(app) = integration::app_by_id(&id) else { return };
            let files: Vec<gio::File> = s.selected_items().iter().map(|i| i.location()).collect();
            let ctx = WidgetExt::display(&s.window).app_launch_context();
            if let Err(e) = app.launch(&files, Some(&ctx)) {
                s.show_banner(&format!("Couldn't launch {}: {}", app.display_name(), e.message()), true);
            }
        });
    }

    /// File-view-only shortcuts (see `VIEW_SHORTCUTS`).
    pub(super) fn install_view_shortcuts(&self) {
        let ctl = gtk::ShortcutController::new();
        for (trigger, action) in VIEW_SHORTCUTS {
            if let Some(t) = gtk::ShortcutTrigger::parse_string(trigger) {
                ctl.add_shortcut(gtk::Shortcut::new(Some(t), Some(gtk::NamedAction::new(action))));
            }
        }
        self.view_stack.add_controller(ctl);
    }

    fn open_terminal(&self, folder: &gio::File) {
        let ok = folder.path().is_some_and(|p| integration::open_terminal(&p));
        if !ok {
            self.show_banner("Couldn't open a terminal here", true);
        }
    }

    fn act_open(self: &Rc<Self>) {
        let items = self.selected_items();
        if let [one] = items.as_slice() {
            self.open_item(one, None);
            return;
        }
        for it in &items {
            if it.is_dir {
                new_window(&self.app, Some(it.location()), Select::none());
            } else {
                self.open_item(it, None);
            }
        }
    }

    fn act_new_folder(self: &Rc<Self>) {
        let cur = self.cur();
        let suggested = file_name(&fileops::unique_child(&cur, "New Folder", false)).unwrap_or_else(|| "New Folder".into());
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: "New folder",
                entry_text: Some(&suggested),
                ok_label: "Create",
                ..Default::default()
            },
            move |name| {
                let Some(s) = w.upgrade() else { return };
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    s.show_banner("That isn't a valid folder name", true);
                    return;
                }
                match cur.child(&name).make_directory(gio::Cancellable::NONE) {
                    Ok(()) => s.load(Select::one(name)),
                    Err(e) => s.show_banner(e.message(), true),
                }
            },
        );
    }

    fn act_rename(self: &Rc<Self>) {
        let items = self.selected_items();
        let [it] = items.as_slice() else { return };
        if self.in_trash() {
            return;
        }
        let it = it.clone();
        let current = it.display.clone();
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: "Rename",
                entry_text: Some(&current),
                ok_label: "Rename",
                select_stem: !it.is_dir,
                ..Default::default()
            },
            move |new| {
                let Some(s) = w.upgrade() else { return };
                let new = new.trim().to_string();
                if new.is_empty() || new == it.display {
                    return;
                }
                if new.contains('/') {
                    s.show_banner("Names can't contain “/”", true);
                    return;
                }
                match it.file().set_display_name(&new, gio::Cancellable::NONE) {
                    Ok(f) => s.load(file_name(&f).map(Select::one).unwrap_or(Select::Keep)),
                    Err(e) => s.show_banner(e.message(), true),
                }
            },
        );
    }

    fn act_trash(self: &Rc<Self>) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        if self.in_trash() {
            return self.act_delete();
        }
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        let msg = format!("Moved {} to the Trash", plural(uris.len(), "item"));
        self.run_op(move || fileops::trash(uris), msg, Select::none());
    }

    fn act_delete(self: &Rc<Self>) {
        let items = self.selected_items();
        let what = match items.as_slice() {
            [] => return,
            [one] => format!("“{}”", one.display),
            many => format!("These {} items", many.len()),
        };
        let body = format!("{what} will be gone for good. This can't be undone.");
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: "Delete permanently?",
                body: Some(&body),
                ok_label: "Delete",
                ok_style: "destructive",
                ..Default::default()
            },
            move |_| {
                if let Some(s) = w.upgrade() {
                    s.run_op(move || fileops::delete(uris), "Deleted".into(), Select::none());
                }
            },
        );
    }

    fn act_compress(self: &Rc<Self>, fmt: Format) {
        let items = self.selected_items();
        let paths: Vec<PathBuf> = items.iter().filter_map(|i| i.local_path.clone()).collect();
        if paths.is_empty() || paths.len() != items.len() {
            return;
        }
        let dest = fileops::unique_child(&self.cur(), &archive::suggested_name(&paths, fmt), false);
        let (Some(dest_path), Some(dest_name)) = (dest.path(), file_name(&dest)) else { return };
        self.show_banner(&format!("Compressing to “{dest_name}”…"), false);
        self.run_op(
            move || match archive::compress(&paths, &dest_path, fmt) {
                Ok(()) => vec![],
                Err(e) => vec![format!("Couldn't compress: {e}")],
            },
            format!("Created “{dest_name}”"),
            Select::one(dest_name),
        );
    }

    fn act_extract(self: &Rc<Self>) {
        let jobs: Vec<(PathBuf, PathBuf, String)> = self
            .selected_items()
            .into_iter()
            .filter(|i| !i.is_dir)
            .filter_map(|i| {
                let src = i.local_path.clone()?;
                let stem = archive::strip_archive_ext(&i.name)?;
                let dest = fileops::unique_child(&i.file().parent()?, stem, false);
                Some((src, dest.path()?, file_name(&dest)?))
            })
            .collect();
        let msg = match jobs.as_slice() {
            [] => return,
            [one] => format!("Extracted to “{}”", one.2),
            many => format!("Extracted {} archives", many.len()),
        };
        let select: HashSet<String> = jobs.iter().map(|j| j.2.clone()).collect();
        self.show_banner("Extracting…", false);
        self.run_op(
            move || {
                jobs.iter()
                    .filter_map(|(src, dest, _)| {
                        let name = src.file_name().unwrap_or_default().to_string_lossy();
                        archive::extract(src, dest).err().map(|e| format!("{name}: {e}"))
                    })
                    .collect()
            },
            msg,
            Select::Names(select),
        );
    }

    fn act_check_updates(self: &Rc<Self>) {
        self.check_updates(true);
    }

    /// Look for a new release. `manual`: the user asked, so report every
    /// outcome; otherwise (the automatic check) speak up only about a newer one.
    pub fn check_updates(self: &Rc<Self>, manual: bool) {
        if UPDATING.get() {
            if manual {
                self.show_banner("Rusty is already updating…", false);
            }
            return;
        }
        if manual {
            self.show_banner("Checking for updates…", false);
        }
        let w = self.weak();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(updates::check).await.unwrap_or(Check::Failed("The check crashed".into()));
            {
                let sh = shared();
                let mut s = sh.settings.borrow_mut();
                s.last_update_check = updates::now_secs();
                s.save();
            }
            let Some(s) = w.upgrade() else { return };
            let current = env!("CARGO_PKG_VERSION");
            let (title, body) = match result {
                Check::Newer(rel) => return s.offer_update(rel),
                _ if !manual => return,
                Check::UpToDate => ("You're up to date".to_string(), format!("Rusty {current} is the latest release.")),
                Check::NoReleases => (
                    "No releases yet".into(),
                    format!("Rusty {current} is installed, and no release has been published on GitHub yet."),
                ),
                Check::Failed(why) => return s.show_banner(&format!("Couldn't check for updates: {why}"), true),
            };
            s.banner_revealer.set_reveal_child(false);
            dialog::show(&s.window, DialogSpec { title: &title, body: Some(&body), show_cancel: false, ..Default::default() }, |_| {});
        });
    }

    fn offer_update(self: &Rc<Self>, rel: updates::Release) {
        self.banner_revealer.set_reveal_child(false);
        let current = env!("CARGO_PKG_VERSION");
        let how = if rel.binary.is_some() {
            "Rusty will download it and install it over this copy."
        } else {
            "Rusty will download the source and build it, which can take a few minutes."
        };
        let body = format!("You have {current}. {how}\n\nWhat's new is listed on the release page:\n{}", rel.page);
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: &format!("Rusty {} is available", rel.version),
                body: Some(&body),
                ok_label: "Update Now",
                ..Default::default()
            },
            move |_| {
                if let Some(s) = w.upgrade() {
                    s.install_update(rel);
                }
            },
        );
    }

    fn install_update(self: &Rc<Self>, rel: updates::Release) {
        if UPDATING.replace(true) {
            return;
        }
        let verb = if rel.binary.is_some() { "Downloading" } else { "Downloading and building" };
        self.show_sticky_banner(&format!("{verb} Rusty {}…", rel.version));
        let w = self.weak();
        glib::spawn_future_local(async move {
            let version = rel.version.clone();
            let result = gio::spawn_blocking(move || updates::install(&rel))
                .await
                .unwrap_or_else(|_| Err("The update crashed".into()));
            UPDATING.set(false);
            let Some(s) = w.upgrade() else { return };
            let exe = match result {
                Ok(exe) => exe,
                Err(why) => {
                    s.banner_revealer.set_reveal_child(false);
                    let body = format!("{why}\n\nYou can also get it from {}", updates::RELEASES_URL);
                    dialog::show(
                        &s.window,
                        DialogSpec { title: "Couldn't update Rusty", body: Some(&body), show_cancel: false, ..Default::default() },
                        |_| {},
                    );
                    return;
                }
            };
            s.banner_revealer.set_reveal_child(false);
            let app = s.window.application();
            dialog::show(
                &s.window,
                DialogSpec {
                    title: &format!("Rusty {version} is installed"),
                    body: Some("Restart Rusty to start using it. Your windows reopen at the same folders."),
                    ok_label: "Restart Now",
                    ..Default::default()
                },
                move |_| {
                    if let Some(app) = app {
                        restart(&app, &exe);
                    }
                },
            );
        });
    }

    fn act_bookmark(&self, folder: &gio::File) {
        if integration::add_bookmark(folder) {
            Win::rebuild_all_panes();
            self.show_banner(&format!("Pinned “{}” to the pane", Self::folder_label(folder)), false);
        } else {
            self.show_banner("Already pinned", false);
        }
    }
}

thread_local! {
    /// An update is downloading or installing.
    static UPDATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Quit, then start the (new) binary again with every window's folder.
/// The relaunch waits for this process to exit, so it becomes the new
/// primary instance instead of handing its folders back to us.
fn restart(app: &gtk::Application, exe: &std::path::Path) {
    let uris: Vec<String> = all_windows().iter().map(|w| w.cur.borrow().uri().to_string()).collect();
    let script = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; shift; exec \"$@\"";
    let spawned = std::process::Command::new("sh")
        .args(["-c", script, "rusty-restart", &std::process::id().to_string()])
        .arg(exe)
        .args(&uris)
        .spawn();
    if spawned.is_ok() {
        app.activate_action("quit", None);
        // A `--daemon` instance stays up without windows; this one must exit.
        app.quit();
    }
}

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
