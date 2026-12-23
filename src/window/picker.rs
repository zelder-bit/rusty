//! Picker mode: a Rusty window that chooses files, a folder or a place to
//! save for someone else (another app through `portal.rs`, or Extract To…).
//!
//! It is the ordinary window with a bar along the bottom (name, file types,
//! Cancel and the accept button). Only the actions in `ACTIONS` exist in it,
//! so nothing in a picker can move, rename or delete files.

use super::{Select, Win, item_of};
use crate::dialog::{self, DialogSpec};
use crate::fileops::{self, FileItem};
use crate::shared;

use gtk::{gdk, gio, glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

/// A named file type, as the portal sends it: globs (0) and MIME types (1).
pub type Filter = (String, Vec<(u32, String)>);
/// An extra option the app wants asked: id, label, (id, label) of each
/// choice (none: a tick box), and the initial choice.
pub type Choice = (String, String, Vec<(String, String)>, String);

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    #[default]
    Files,
    Folder,
    Save,
}

#[derive(Default, Debug)]
pub struct Request {
    pub what: What,
    pub multiple: bool,
    /// Window title and accept button; empty for Rusty's own wording.
    pub title: String,
    pub accept: String,
    /// Where to start (default: home).
    pub folder: Option<gio::File>,
    /// Suggested name, when saving.
    pub name: String,
    pub filters: Vec<Filter>,
    /// Index into `filters` of the one to start with.
    pub filter: usize,
    pub choices: Vec<Choice>,
}

#[derive(Debug)]
pub struct Picked {
    /// Always `file://` URIs, at least one.
    pub uris: Vec<String>,
    pub filter: Option<Filter>,
    /// (choice id, picked id) for each of the request's choices.
    pub choices: Vec<(String, String)>,
}

/// Gets the answer once; None if the picker was cancelled or closed.
type Done = Box<dyn FnOnce(Option<Picked>)>;

/// The window actions a picker keeps.
const ACTIONS: &[&str] = &[
    "back", "forward", "up", "home", "reload", "close", "location", "search", "new-folder", "view-tiles", "view-list",
    "bookmark", "bookmark-selected", "copy-path", "select-all",
];

enum ChoiceWidget {
    Tick(gtk::CheckButton),
    List(gtk::DropDown),
}

pub(super) struct Picker {
    req: Request,
    done: RefCell<Option<Done>>,
    /// `req.filters`, in the form GTK can match with.
    filters: Vec<gtk::FileFilter>,
    pub(super) bar: gtk::Box,
    name: gtk::Entry,
    /// Which folder would be chosen (folder pickers).
    note: gtk::Label,
    types: Option<gtk::DropDown>,
    choices: Vec<ChoiceWidget>,
    cancel: gtk::Button,
    ok: gtk::Button,
}

impl Picker {
    fn new(req: Request, done: Done) -> Self {
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 8);
        bar.add_css_class("picker-bar");

        let name = gtk::Entry::builder().text(&req.name).hexpand(true).build();
        if req.what == What::Save {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.append(&gtk::Label::builder().label("_Name").use_underline(true).mnemonic_widget(&name).build());
            row.append(&name);
            bar.append(&row);
        }

        let mut choices = vec![];
        if !req.choices.is_empty() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            for (_, label, options, initial) in &req.choices {
                if options.is_empty() {
                    let tick = gtk::CheckButton::builder().label(label).active(initial == "true").build();
                    row.append(&tick);
                    choices.push(ChoiceWidget::Tick(tick));
                } else {
                    let list = drop_down(options.iter().map(|(_, l)| l.as_str()), options.iter().position(|(id, _)| id == initial));
                    row.append(&gtk::Label::builder().label(label).mnemonic_widget(&list).build());
                    row.append(&list);
                    choices.push(ChoiceWidget::List(list));
                }
            }
            bar.append(&row);
        }

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let note = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::Start).build();
        row.append(&note);
        let types = (!req.filters.is_empty()).then(|| {
            let list = drop_down(req.filters.iter().map(|(n, _)| n.as_str()), Some(req.filter));
            list.set_tooltip_text(Some("File type"));
            row.append(&list);
            list
        });
        let cancel = gtk::Button::with_label("Cancel");
        let ok = gtk::Button::with_mnemonic(match (req.accept.as_str(), req.what) {
            ("", What::Files) => "_Open",
            ("", What::Folder) => "_Select",
            ("", What::Save) => "_Save",
            (label, _) => label,
        });
        ok.add_css_class("suggested");
        row.append(&cancel);
        row.append(&ok);
        bar.append(&row);

        let filters = req.filters.iter().map(|f| gtk::FileFilter::from_gvariant(&f.to_variant())).collect();
        Picker { req, done: RefCell::new(Some(done)), filters, bar, name, note, types, choices, cancel, ok }
    }

    /// Whether the views list `it`: folders always, files if they can be
    /// chosen and are of the type picked in the bar.
    pub(super) fn shows(&self, it: &FileItem) -> bool {
        it.is_dir || (self.req.what != What::Folder && self.current_filter().is_none_or(|i| matches(&self.filters[i], it)))
    }

    fn current_filter(&self) -> Option<usize> {
        self.types.as_ref().map(|t| t.selected() as usize).filter(|i| *i < self.filters.len())
    }

    /// Whether the accept button can act on `sel` in the folder `cur`.
    fn can_accept(&self, sel: &[FileItem], cur: &gio::File) -> bool {
        let count = sel.len() <= 1 || self.req.multiple;
        match self.req.what {
            // One folder: it opens. Several items: files only.
            What::Files => !sel.is_empty() && count && (sel.len() == 1 || sel.iter().all(|i| !i.is_dir)),
            What::Folder => count && (!sel.is_empty() || cur.path().is_some()),
            What::Save => !self.name.text().trim().is_empty(),
        }
    }
}

fn drop_down<'a>(labels: impl Iterator<Item = &'a str>, selected: Option<usize>) -> gtk::DropDown {
    let list = gtk::DropDown::from_strings(&labels.collect::<Vec<_>>());
    list.set_selected(selected.unwrap_or(0) as u32);
    list
}

fn matches(filter: &gtk::FileFilter, it: &FileItem) -> bool {
    let info = gio::FileInfo::new();
    info.set_display_name(&it.display);
    info.set_content_type(&it.ctype);
    filter.match_(&info)
}

/// The `file://` URI another app can use. Network places have one through
/// their gvfs mount; Trash and unmounted places don't.
fn local_uri(f: &gio::File) -> Option<String> {
    file_uri(&f.path()?)
}

/// Not through gio::File: given a path in a gvfs mount, its URI is smb:// or
/// the like again, which most apps can't open.
pub fn file_uri(path: &std::path::Path) -> Option<String> {
    glib::filename_to_uri(path, None).ok().map(Into::into)
}

/// What a name typed in the save bar refers to: a plain name in `cur`, or a
/// relative, absolute or `~/` path.
fn save_target(cur: &gio::File, text: &str) -> gio::File {
    match text.strip_prefix("~/") {
        Some(rest) => gio::File::for_path(glib::home_dir().join(rest)),
        None => cur.resolve_relative_path(text),
    }
}

impl Win {
    /// Open a picker. The caller makes it transient for its parent and presents it.
    pub fn open_picker(app: &gtk::Application, req: Request, done: impl FnOnce(Option<Picked>) + 'static) -> Rc<Win> {
        let folder = req.folder.clone();
        let win = Win::create(app, folder, Select::none(), Some(Picker::new(req, Box::new(done))));
        shared().windows.borrow_mut().push(win.clone());
        win
    }

    pub fn is_picker(&self) -> bool {
        self.pick.is_some()
    }

    pub(super) fn connect_picker(self: &Rc<Self>) {
        let Some(p) = &self.pick else { return };
        for name in self.window.list_actions() {
            if !ACTIONS.contains(&name.as_str()) {
                self.window.remove_action(&name);
            }
        }
        let title = match (p.req.title.as_str(), p.req.what) {
            ("", What::Files) => "Open",
            ("", What::Folder) => "Choose a folder",
            ("", What::Save) => "Save",
            (t, _) => t,
        };
        self.window.set_title(Some(title));

        let w = self.weak();
        p.cancel.connect_clicked(glib::clone!(#[strong] w, move |_| {
            if let Some(s) = w.upgrade() {
                s.window.close();
            }
        }));
        p.ok.connect_clicked(glib::clone!(#[strong] w, move |_| {
            if let Some(s) = w.upgrade() {
                s.accept_pick();
            }
        }));
        p.name.connect_activate(glib::clone!(#[strong] w, move |_| {
            if let Some(s) = w.upgrade() {
                s.accept_pick();
            }
        }));
        let typed = p.name.connect_changed(glib::clone!(#[strong] w, move |e| {
            let Some(s) = w.upgrade() else { return };
            // Typing another name lets go of the file it came from, so a
            // reload can't put the old name back.
            if s.selected_items().iter().any(|i| i.display != e.text()) {
                s.selection.unselect_all();
            }
            s.update_picker();
        }));
        // Clicking a file while saving takes its name.
        self.selection.connect_selection_changed(glib::clone!(#[strong] w, move |_, _, _| {
            let Some(s) = w.upgrade() else { return };
            let Some(p) = &s.pick else { return };
            if let [it] = s.selected_items().as_slice() {
                if p.req.what == What::Save && !it.is_dir && p.name.text() != it.display {
                    // Not typing, so the file stays selected.
                    p.name.block_signal(&typed);
                    p.name.set_text(&it.display);
                    p.name.unblock_signal(&typed);
                    s.update_picker();
                }
            }
        }));
        if let Some(types) = &p.types {
            types.connect_selected_notify(glib::clone!(#[strong] w, move |_| {
                if let Some(s) = w.upgrade() {
                    s.refilter();
                }
            }));
        }
        let esc = gtk::EventControllerKey::new();
        esc.connect_key_pressed(move |_, key, _, _| match w.upgrade() {
            Some(s) if key == gdk::Key::Escape => {
                s.window.close();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(esc);

        if p.req.what == What::Save {
            p.name.grab_focus();
            let (name, stem) = (p.name.clone(), fileops::split_ext(&p.req.name).0.chars().count());
            glib::idle_add_local_once(move || name.select_region(0, stem as i32));
        }
        self.update_picker();
    }

    /// Follow the selection, folder and name: what can be accepted now.
    pub(super) fn update_picker(&self) {
        let Some(p) = &self.pick else { return };
        let (sel, cur) = (self.selected_items(), self.cur());
        p.ok.set_sensitive(p.can_accept(&sel, &cur));
        let only_one = !p.req.multiple && p.req.what != What::Save && sel.len() > 1;
        p.note.set_text(&match (p.req.what, sel.as_slice()) {
            _ if only_one => "Choose just one".to_string(),
            (What::Files, [_, _, ..]) if sel.iter().any(|i| i.is_dir) => "Choose files only".to_string(),
            (What::Folder, []) => format!("Folder: {}", cur.parse_name()),
            (What::Folder, [one]) => format!("Folder: {}", one.location().parse_name()),
            _ => String::new(),
        });
    }

    /// Enter or a double-click on a file.
    pub(super) fn activate_in_picker(self: &Rc<Self>, it: &FileItem) {
        let Some(p) = &self.pick else { return };
        match p.req.what {
            // Enter acts on one item, but the user may have selected more.
            What::Files if self.selected_items().iter().any(|i| i.location().equal(&it.location())) => self.accept_pick(),
            What::Files => self.finish_pick(&[it.location()]),
            What::Save => {
                p.name.set_text(&it.display);
                self.accept_pick();
            }
            What::Folder => {}
        }
    }

    fn accept_pick(self: &Rc<Self>) {
        let Some(p) = &self.pick else { return };
        let (sel, cur) = (self.selected_items(), self.cur());
        if !p.can_accept(&sel, &cur) {
            return;
        }
        let places = || sel.iter().map(FileItem::location).collect::<Vec<_>>();
        match p.req.what {
            What::Files => match sel.as_slice() {
                [one] if one.is_dir => self.navigate(one.location(), true, Select::none()),
                _ => self.finish_pick(&places()),
            },
            What::Folder if sel.is_empty() => self.finish_pick(&[cur]),
            What::Folder => self.finish_pick(&places()),
            What::Save => self.accept_save(p.name.text().trim()),
        }
    }

    fn accept_save(self: &Rc<Self>, name: &str) {
        let target = save_target(&self.cur(), name);
        let kind = |f: &gio::File| f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
        if kind(&target) == gio::FileType::Directory {
            self.navigate(target, true, Select::none());
            return;
        }
        let folder = target.parent().filter(|f| kind(f) == gio::FileType::Directory);
        let Some(folder) = folder else {
            self.show_banner("That folder doesn't exist", true);
            return;
        };
        if !target.query_exists(gio::Cancellable::NONE) {
            self.finish_pick(&[target]);
            return;
        }
        let title = format!("Replace “{}”?", fileops::base(&target));
        let body = format!("It's already in “{}”. Saving over it replaces what's in it.", Self::folder_label(&folder));
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec { title: &title, body: Some(&body), ok_label: "Replace", ok_style: "destructive", ..Default::default() },
            move |_| {
                if let Some(s) = w.upgrade() {
                    s.finish_pick(&[target]);
                }
            },
        );
    }

    fn finish_pick(&self, files: &[gio::File]) {
        let Some(p) = &self.pick else { return };
        let Some(uris) = files.iter().map(local_uri).collect::<Option<Vec<_>>>() else {
            self.show_banner("Other apps can't use files from here. Copy them to a folder first.", true);
            return;
        };
        let choices = p.req.choices.iter().zip(&p.choices).map(|((id, _, options, _), widget)| {
            let picked = match widget {
                ChoiceWidget::Tick(t) => t.is_active().to_string(),
                ChoiceWidget::List(l) => options.get(l.selected() as usize).map(|o| o.0.clone()).unwrap_or_default(),
            };
            (id.clone(), picked)
        });
        let picked = Picked { uris, filter: p.current_filter().map(|i| p.req.filters[i].clone()), choices: choices.collect() };
        let done = p.done.take();
        if let Some(done) = done {
            done(Some(picked));
        }
        self.window.close();
    }

    /// The window is closing: unless something was picked, that's a "cancel".
    pub(super) fn cancel_pick(&self) {
        let done = self.pick.as_ref().and_then(|p| p.done.take());
        if let Some(done) = done {
            done(None);
        }
    }

    /// Show a file dropped on a picker, rather than moving it.
    pub(super) fn show_dropped(self: &Rc<Self>, files: &[gio::File]) -> bool {
        let names = files.iter().filter_map(super::file_name).collect();
        let Some(folder) = files.first().and_then(|f| f.parent()) else { return false };
        self.navigate(folder, true, Select::Names(names));
        true
    }

    /// Whether the folder has items the picker doesn't list.
    pub(super) fn picker_hides_items(&self) -> bool {
        let Some(p) = &self.pick else { return false };
        (0..self.store.n_items()).filter_map(|i| self.store.item(i).as_ref().and_then(item_of)).any(|it| !p.shows(&it))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, ctype: &str) -> FileItem {
        let info = gio::FileInfo::new();
        info.set_name(name);
        info.set_display_name(name);
        info.set_content_type(ctype);
        info.set_file_type(if ctype == "inode/directory" { gio::FileType::Directory } else { gio::FileType::Regular });
        info.set_is_hidden(false);
        info.set_attribute_boolean("standard::is-backup", false);
        info.set_size(1);
        let icon = gio::ThemedIcon::new("text-x-generic");
        info.set_icon(&icon);
        info.set_symbolic_icon(&icon);
        FileItem::from_info(&gio::File::for_path("/tmp").child(name), &info)
    }

    #[test]
    fn save_names_and_paths() {
        let cur = gio::File::for_path("/srv/docs");
        let path = |t: &str| save_target(&cur, t).path().unwrap();
        assert_eq!(path("a b.txt"), std::path::Path::new("/srv/docs/a b.txt"));
        assert_eq!(path("sub/a.txt"), std::path::Path::new("/srv/docs/sub/a.txt"));
        assert_eq!(path("/etc/a.txt"), std::path::Path::new("/etc/a.txt"));
        assert_eq!(path("~/a.txt"), glib::home_dir().join("a.txt"));
        assert_eq!(path("~a.txt"), std::path::Path::new("/srv/docs/~a.txt"));
    }

    #[test]
    fn only_local_files_are_handed_out() {
        assert_eq!(local_uri(&gio::File::for_path("/tmp/a b")).as_deref(), Some("file:///tmp/a%20b"));
        assert_eq!(local_uri(&gio::File::for_uri("trash:///x")), None);
    }

    /// One test, as GTK runs on one thread: `xvfb-run cargo test -- --ignored picker`.
    #[test]
    #[ignore = "needs a display, and GTK to itself"]
    fn filters_and_accept_rules() {
        gtk::init().expect("needs a display, e.g. xvfb-run");
        let images: Filter = ("Images".into(), vec![(0, "*.[pP][nN][gG]".into()), (1, "image/jpeg".into())]);
        let all: Filter = ("All".into(), vec![(0, "*".into())]);
        let picker = |what, multiple| {
            Picker::new(Request { what, multiple, filters: vec![images.clone(), all.clone()], ..Default::default() }, Box::new(|_| {}))
        };
        let (png, jpg) = (item("A.PNG", "image/png"), item("photo", "image/jpeg"));
        let (txt, dir) = (item("a.txt", "text/plain"), item("d", "inode/directory"));
        let here = gio::File::for_path("/tmp");

        let p = picker(What::Files, false);
        assert!(p.shows(&png) && p.shows(&jpg) && p.shows(&dir) && !p.shows(&txt));
        p.types.as_ref().unwrap().set_selected(1);
        assert!(p.shows(&txt));
        assert!(!p.can_accept(&[], &here));
        assert!(p.can_accept(std::slice::from_ref(&png), &here) && p.can_accept(std::slice::from_ref(&dir), &here));
        assert!(!p.can_accept(&[png.clone(), jpg.clone()], &here), "one file only");

        let p = picker(What::Files, true);
        assert!(p.can_accept(&[png.clone(), jpg.clone()], &here));
        assert!(!p.can_accept(&[png.clone(), dir.clone()], &here), "no folders among files");

        let p = picker(What::Folder, false);
        assert!(!p.shows(&png) && p.shows(&dir));
        assert!(p.can_accept(&[], &here), "the folder being shown");
        assert!(!p.can_accept(&[], &gio::File::for_uri("trash:///")));

        let p = picker(What::Save, false);
        assert!(!p.can_accept(&[], &here));
        p.name.set_text(" x ");
        assert!(p.can_accept(&[], &here));
    }
}
