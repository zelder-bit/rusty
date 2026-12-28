//! Window actions (`win.*`), the file actions behind them, and the file-view shortcuts.

use super::picker::{Request, What};
use super::{Select, Win, file_name, plural};
use crate::archive::{self, Format};
use crate::dialog::{self, DialogSpec};
use crate::fileops;
use crate::integration;
use crate::settings::View;
use crate::new_window;

use gtk::{gio, glib, prelude::*};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

const SHORTCUTS: &str = "Enter  open    ·    Backspace / Alt+Up  parent folder    ·    Alt+Home  home folder\n\
Alt+Left / Alt+Right  back / forward (mouse side buttons too)\n\
Ctrl+L  type a location (Tab completes it)    ·    Ctrl+F or just start typing  filter\n\
Ctrl+Enter in the filter  search with AI\n\
Ctrl+C / Ctrl+X / Ctrl+V  copy / cut / paste\n\
F2  rename    ·    Alt+Enter  properties\n\
Delete  trash    ·    Shift+Delete  delete\n\
Ctrl+Shift+N  new folder    ·    Ctrl+N  new window    ·    Ctrl+W  close\n\
Ctrl+H  hidden files    ·    Ctrl+1 / Ctrl+2  tiles / details\n\
Ctrl+D  pin folder to pane    ·    F4  terminal here    ·    F5  reload\n\
Ctrl+Shift+A  recent chats (files your coding agents touched)";

/// Keys handled only while the file view has focus, so they don't steal
/// Ctrl+C / Delete / Backspace from the location and search entries. Menus
/// show the last of an action's keys, so the number pad's come first.
const VIEW_SHORTCUTS: &[(&str, &str)] = &[
    ("<Control>c", "win.copy"),
    ("<Control>x", "win.cut"),
    ("<Control>v", "win.paste"),
    ("KP_Delete", "win.trash"),
    ("Delete", "win.trash"),
    ("<Shift>KP_Delete", "win.delete"),
    ("<Shift>Delete", "win.delete"),
    ("BackSpace", "win.up"),
    ("<Alt>KP_Enter", "win.properties"),
    ("<Alt>Return", "win.properties"),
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
        self.add_act("home", |s| s.navigate(gio::File::for_path(glib::home_dir()), true, Select::none()));
        self.add_act("reload", |s| s.load(Select::Keep));
        self.add_act("close", |s| s.window.close());
        self.add_act("location", |s| {
            s.completion.start(&s.cur());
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
        self.add_act("new-folder", |s| s.act_new(true));
        self.add_act("new-file", |s| s.act_new(false));
        self.add_act("open", |s| s.act_open());
        self.add_act("run", |s| {
            if let Some((it, kind, path)) = s.selected_runnable() {
                s.run_item(&it, kind, path);
            }
        });
        self.add_act("run-in-terminal", |s| s.act_run_in_terminal());
        self.add_act("properties", |s| s.act_properties());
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
        self.add_string_act("open-dir-in", |s, id| s.open_dir_in(&id, s.cur()));
        self.add_string_act("open-selected-dir-in", |s, id| {
            if let Some(it) = s.selected_items().into_iter().find(|i| i.is_dir) {
                s.open_dir_in(&id, it.location());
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
        self.add_act("create-link", |s| {
            let paths: Vec<PathBuf> = s.selected_items().into_iter().filter_map(|i| i.local_path).collect();
            let msg = format!("Created {}", plural(paths.len(), "link"));
            s.run_op(move || fileops::link(paths), msg, Select::Keep);
        });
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
        self.add_act("extract", |s| s.act_extract(None));
        self.add_act("extract-to", |s| s.act_extract_to());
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
        let ok = folder.path().is_some_and(|p| crate::desktop::open_terminal(&p, &[]));
        if !ok {
            self.show_banner("Couldn't open a terminal here", true);
        }
    }

    /// Open `folder` as a project in the editor with desktop id `id`.
    fn open_dir_in(&self, id: &str, folder: gio::File) {
        let Some(app) = integration::app_by_id(id) else { return };
        let ctx = WidgetExt::display(&self.window).app_launch_context();
        if let Err(e) = app.launch(&[folder], Some(&ctx)) {
            self.show_banner(&format!("Couldn't launch {}: {}", app.display_name(), e.message()), true);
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

    /// Ask for a name, then make an empty folder or file with it here.
    fn act_new(self: &Rc<Self>, folder: bool) {
        let cur = self.cur();
        let (title, name) = if folder { ("New folder", "New Folder") } else { ("New file", "New File.txt") };
        let suggested = file_name(&fileops::unique_child(&cur, name, false)).unwrap_or_else(|| name.into());
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title,
                entry_text: Some(&suggested),
                ok_label: "Create",
                select_stem: !folder,
                ..Default::default()
            },
            move |name| {
                let Some(s) = w.upgrade() else { return };
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    s.show_banner("That isn't a valid name", true);
                    return;
                }
                let new = cur.child(&name);
                let made = if folder {
                    new.make_directory(gio::Cancellable::NONE)
                } else {
                    // Fails if there is one already, rather than emptying it.
                    new.create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE).map(|_| ())
                };
                match made {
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

    /// Extract the selected archives, each into a new folder (or file, for a
    /// single compressed file) next to the archive, or inside `into` if given.
    fn act_extract(self: &Rc<Self>, into: Option<gio::File>) {
        let jobs: Vec<(PathBuf, PathBuf, String)> = self
            .selected_items()
            .into_iter()
            .filter(|i| !i.is_dir)
            .filter_map(|i| {
                let src = i.local_path.clone()?;
                let stem = archive::strip_archive_ext(&i.name)?;
                let folder = into.clone().or_else(|| i.file().parent())?;
                let dest = if archive::extracts_to_file(&i.name) {
                    fileops::unique_child(&folder, stem, false)
                } else {
                    fileops::unique_folder_child(&folder, stem)
                };
                Some((src, dest.path()?, file_name(&dest)?))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        if let Some(folder) = into {
            // Show where the files land; the op reloads this folder when done.
            self.navigate(folder, true, Select::Keep);
        }
        let msg = match jobs.as_slice() {
            [] => unreachable!(),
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

    /// Ask for a folder, then extract the selected archives into it.
    fn act_extract_to(self: &Rc<Self>) {
        let req = Request {
            what: What::Folder,
            title: "Extract To".into(),
            accept: "Extract".into(),
            folder: Some(self.cur()),
            ..Default::default()
        };
        let w = self.weak();
        let picker = Win::open_picker(&self.app, req, move |picked| {
            if let (Some(s), Some(p)) = (w.upgrade(), picked) {
                s.act_extract(Some(gio::File::for_uri(&p.uris[0])));
            }
        });
        picker.window.set_transient_for(Some(&self.window));
        picker.window.set_modal(true);
        picker.window.present();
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
