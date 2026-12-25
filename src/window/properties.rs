//! The Properties window: details, the app a type opens with, permissions.

use super::{Select, Win, plural};
use crate::dialog::ScrollDialog;
use crate::fileops::{self, FileItem};
use crate::integration;
use crate::launch::{self, Runs};
use crate::properties::{self, Access, CLASSES, Details, Tally};

use gtk::{gio, glib, pango, prelude::*};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// Rows of a dim label and a value.
#[derive(Clone)]
struct Rows {
    grid: gtk::Grid,
}

impl Rows {
    fn new() -> Self {
        Rows { grid: gtk::Grid::builder().column_spacing(18).row_spacing(8).build() }
    }

    fn add(&self, label: &str, value: &impl IsA<gtk::Widget>) {
        let row = std::iter::successors(self.grid.first_child(), |w| w.next_sibling()).count() as i32 / 2;
        let l = gtk::Label::builder().label(label).xalign(0.0).width_chars(12).build();
        l.set_valign(if value.is::<gtk::Label>() { gtk::Align::Start } else { gtk::Align::Center });
        l.add_css_class("dialog-body");
        value.set_hexpand(true);
        self.grid.attach(&l, 0, row, 1, 1);
        self.grid.attach(value, 1, row, 1, 1);
    }

    fn text(&self, label: &str, value: &str) -> gtk::Label {
        let v = gtk::Label::builder()
            .label(value)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .selectable(true)
            .build();
        self.add(label, &v);
        v
    }

    fn time(&self, label: &str, secs: u64) {
        let when = glib::DateTime::from_unix_local(secs as i64).and_then(|t| t.format("%-d %B %Y, %H:%M"));
        if let (true, Ok(when)) = (secs > 0, when) {
            self.text(label, &when);
        }
    }
}

fn size_text(n: u64) -> String {
    let short = fileops::human_size(n);
    if n < 1000 {
        return short;
    }
    let digits = n.to_string();
    let groups: Vec<&str> = digits.as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    format!("{short} ({} bytes)", groups.join(","))
}

fn heading(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).margin_top(10).build();
    l.add_css_class("settings-title");
    l.add_css_class("properties-heading");
    l
}

impl Win {
    /// Properties of the selection, or of the open folder if nothing is selected.
    pub(super) fn act_properties(self: &Rc<Self>) {
        if self.pick.is_some() {
            return;
        }
        let items = self.selected_items();
        if items.len() > 1 {
            self.show_group(&items);
            return;
        }
        let known = items.into_iter().next();
        let folder = self.cur();
        let uri = known.as_ref().map_or_else(|| folder.uri().to_string(), |i| i.uri.clone());
        let w = self.weak();
        glib::spawn_future_local(async move {
            let read = gio::spawn_blocking(move || {
                let details = properties::read(&uri);
                let item = known.or_else(|| {
                    let f = gio::File::for_uri(&uri);
                    let info = f.query_info(fileops::ATTRS, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok()?;
                    Some(FileItem::from_info(&f, &info))
                });
                (item, details)
            });
            let Ok((item, details)) = read.await else { return };
            let Some(s) = w.upgrade() else { return };
            match item {
                Some(it) => s.show_properties(it, details),
                None => s.show_banner("Couldn't read the properties of this folder", true),
            }
        });
    }

    /// Several items: how many, and how much they take up together.
    fn show_group(self: &Rc<Self>, items: &[FileItem]) {
        let d = ScrollDialog::new(&self.window, &plural(items.len(), "item"), "");
        d.window.set_default_size(480, 300);
        let rows = Rows::new();
        let folders = items.iter().filter(|i| i.is_dir).count();
        rows.text("Location", &self.cur().parse_name());
        let size = rows.text("In all", "");
        let dirs = items.iter().filter(|i| i.is_dir).filter_map(|i| i.local_path.clone()).collect();
        let bytes = items.iter().map(|i| i.size).sum();
        count_into(&d.window, &size, dirs, [(items.len() - folders) as u64, folders as u64, bytes]);
        d.set_content(&rows.grid);
        present(&d);
    }

    fn show_properties(self: &Rc<Self>, it: FileItem, details: Details) {
        let kind = if it.is_dir || it.ctype.is_empty() { it.type_desc.clone() } else { format!("{} ({})", it.type_desc, it.ctype) };
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let d = ScrollDialog::new(&self.window, &it.display, &kind);
        bx.append(&self.detail_rows(&d, &it, &details).grid);

        let runs = launch::runs(&it.name, &it.ctype);
        let opens_with = (!it.is_dir && !self.in_trash() && !matches!(runs, Some(Runs::AppImage | Runs::Program)))
            .then(|| OpensWith::build(&it, &bx))
            .flatten();

        // Items in the Trash keep the permissions they had.
        let path = it.local_path.clone().filter(|_| !self.in_trash());
        let perms = details.mode.map(|mode| Rc::new(Permissions::build(&it, &details, mode, path.is_some(), &bx)));

        let tall = perms.is_some();
        d.window.set_default_size(540, if tall { 690 } else { 400 });
        d.set_content(&bx);

        if opens_with.is_some() || perms.as_ref().is_some_and(|p| p.editable) {
            let save = d.add_ok("Save");
            save.set_sensitive(false);
            // Save lights up once something differs from how it was.
            let opens_with = opens_with.map(Rc::new);
            // Its handlers hold the widgets weakly; the Save button owns them.
            let update: Rc<dyn Fn()> = {
                let (o, p) = (opens_with.as_ref().map(Rc::downgrade), perms.as_ref().map(Rc::downgrade));
                let save = save.downgrade();
                Rc::new(move || {
                    let app = o.as_ref().and_then(|o| o.upgrade()).is_some_and(|o| o.chosen().is_some());
                    let mode = p.as_ref().and_then(|p| p.upgrade()).is_some_and(|p| p.refresh());
                    if let Some(b) = save.upgrade() {
                        b.set_sensitive(app || mode);
                    }
                })
            };
            if let Some(o) = &opens_with {
                let update = update.clone();
                o.pick.connect_selected_notify(move |_| update());
            }
            if let Some(p) = &perms {
                for a in &p.access {
                    let update = update.clone();
                    a.connect_selected_notify(move |_| update());
                }
                p.run.connect_toggled(move |_| update());
            }
            let w = self.weak();
            save.connect_clicked(glib::clone!(#[weak(rename_to = window)] d.window, move |_| {
                let Some(s) = w.upgrade() else { return };
                let app = opens_with.as_ref().and_then(|o| o.chosen());
                let mode = perms.as_ref().and_then(|p| p.changed());
                window.destroy();
                s.save_properties(&it, app, mode);
            }));
        }
        present(&d);
    }

    fn save_properties(self: &Rc<Self>, it: &FileItem, app: Option<gio::AppInfo>, mode: Option<u32>) {
        if let Some(app) = app {
            if let Err(e) = app.set_as_default_for_type(&it.ctype) {
                self.show_banner(&format!("Couldn't set {} as the default: {}", app.display_name(), e.message()), true);
                return;
            }
            self.show_banner(&format!("{} files now open with {}", it.type_desc, app.display_name()), false);
        }
        if let (Some(mode), Some(path)) = (mode, it.local_path.clone()) {
            let done = format!("Changed the permissions of “{}”", it.display);
            self.run_op(move || launch::set_mode(&path, mode).err().into_iter().collect(), done, Select::Keep);
        }
    }

    fn detail_rows(&self, d: &ScrollDialog, it: &FileItem, details: &Details) -> Rows {
        let rows = Rows::new();
        let location = it.file().parent().map(|p| p.parse_name().to_string());
        if let Some(from) = &it.orig_path {
            rows.text("Was in", &from.parent().unwrap_or(from).to_string_lossy());
        } else if let Some(l) = location {
            rows.text("Location", &l);
        }
        if let Some(t) = &details.link_target {
            rows.text("Links to", t);
        }
        if !it.is_dir {
            rows.text("Size", &size_text(it.size));
        } else if let Some(p) = &it.local_path {
            let size = rows.text("Contains", "");
            count_into(&d.window, &size, vec![p.clone()], [0; 3]);
        }
        rows.time("Modified", it.mtime);
        rows.time("Opened", details.accessed);
        rows.time("Created", details.created);
        if let (true, Some((free, size))) = (it.is_dir, details.drive) {
            rows.text("Drive", &format!("{} free of {}", fileops::human_size(free), fileops::human_size(size)));
        }
        rows
    }
}

/// Show the dialog with focus on its first button: text that can be selected
/// would take the focus otherwise, and come up selected.
fn present(d: &ScrollDialog) {
    GtkWindowExt::set_focus(&d.window, d.buttons.first_child().as_ref());
    d.present();
}

/// Count what's inside `folders` on a worker thread, showing the numbers in
/// `label` as they grow. `from` is the files, folders and bytes to start from. Closing `window` stops it.
fn count_into(window: &gtk::Window, label: &gtk::Label, folders: Vec<PathBuf>, from: [u64; 3]) {
    let tally = Arc::new(Tally::default());
    let t = tally.clone();
    gio::spawn_blocking(move || properties::count(folders, &t));
    let t = tally.clone();
    window.connect_destroy(move |_| t.stop.store(true, Relaxed));
    let show = move |label: &gtk::Label| {
        let done = tally.done.load(Relaxed);
        let [files, folders, bytes] = [from[0] + tally.files.load(Relaxed), from[1] + tally.folders.load(Relaxed), from[2] + tally.bytes.load(Relaxed)];
        let mut text = plural(files as usize, "file");
        if folders > 0 {
            text += &format!(", {}", plural(folders as usize, "folder"));
        }
        text += &format!(", {}", fileops::human_size(bytes));
        if !done {
            text += " so far…";
        } else if tally.unread.load(Relaxed) > 0 {
            text += ", not counting folders you can't open";
        }
        label.set_text(&text);
        done
    };
    show(label);
    let label = label.downgrade();
    glib::timeout_add_local(Duration::from_millis(150), move || match label.upgrade() {
        Some(l) if !show(&l) => glib::ControlFlow::Continue,
        _ => glib::ControlFlow::Break,
    });
}

/// The app that opens every file of this type.
struct OpensWith {
    apps: Vec<gio::AppInfo>,
    /// Which of them does now.
    now: Option<usize>,
    pick: gtk::DropDown,
}

impl OpensWith {
    fn build(it: &FileItem, bx: &gtk::Box) -> Option<Self> {
        let apps = integration::apps_for(&it.ctype);
        if apps.is_empty() {
            return None;
        }
        let default = gio::AppInfo::default_for_type(&it.ctype, false).and_then(|a| a.id());
        let now = apps.iter().position(|a| default.is_some() && a.id() == default);
        let mut names: Vec<String> = apps.iter().map(|a| a.display_name().to_string()).collect();
        if now.is_none() {
            names.push("Not chosen".into());
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let pick = gtk::DropDown::from_strings(&names);
        pick.set_selected(now.unwrap_or(apps.len()) as u32);
        let rows = Rows::new();
        rows.add("Opens with", &pick);
        bx.append(&rows.grid);
        bx.append(&note(&format!("For every file of this type ({}).", it.type_desc)));
        Some(OpensWith { apps, now, pick })
    }

    /// The app picked, if it's another one than now.
    fn chosen(&self) -> Option<gio::AppInfo> {
        let i = self.pick.selected() as usize;
        self.apps.get(i).filter(|_| Some(i) != self.now).cloned()
    }
}

fn note(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    l.add_css_class("dialog-body");
    l.add_css_class("ai-note");
    l
}

struct Permissions {
    mode: u32,
    is_dir: bool,
    editable: bool,
    /// Owner, group, others: entries of `Access::ALL`, then "Something else" if it's that now.
    access: Vec<gtk::DropDown>,
    run: gtk::CheckButton,
    text: gtk::Label,
}

impl Permissions {
    fn build(it: &FileItem, details: &Details, mode: u32, local: bool, bx: &gtk::Box) -> Self {
        let editable = local && details.is_owner;
        bx.append(&heading("Permissions"));

        let run = gtk::CheckButton::with_label("Allow running this file as a program");
        run.set_active(properties::can_run(mode));
        run.set_sensitive(editable);
        if !it.is_dir {
            bx.append(&run);
        }

        let rows = Rows::new();
        let who = [details.owner.as_str(), details.group.as_str(), ""];
        let access = CLASSES
            .iter()
            .zip(who)
            .map(|((class, shift), name)| {
                let mut labels: Vec<&str> = Access::ALL.iter().map(|a| a.label()).collect();
                let now = properties::access(mode, *shift, it.is_dir);
                if now.is_none() {
                    labels.push("Something else");
                }
                let d = gtk::DropDown::from_strings(&labels);
                d.set_selected(now.and_then(|n| Access::ALL.iter().position(|a| *a == n)).unwrap_or(Access::ALL.len()) as u32);
                d.set_sensitive(editable);
                let label = if name.is_empty() { class.to_string() } else { format!("{class} ({name})") };
                rows.add(&label, &d);
                d
            })
            .collect();
        let text = rows.text("In full", &properties::mode_text(mode));
        text.add_css_class("monospace");
        bx.append(&rows.grid);

        if local && !details.is_owner {
            let owner = if details.owner.is_empty() { "the owner" } else { &details.owner };
            bx.append(&note(&format!("Only {owner} can change these.")));
        }
        Permissions { mode, is_dir: it.is_dir, editable, access, run, text }
    }

    /// The mode as picked, if it's another one than now.
    fn changed(&self) -> Option<u32> {
        if !self.editable {
            return None;
        }
        let mut wanted = [None; 3];
        for (i, (d, (_, shift))) in self.access.iter().zip(CLASSES).enumerate() {
            let pick = Access::ALL.get(d.selected() as usize).copied();
            wanted[i] = pick.filter(|p| Some(*p) != properties::access(self.mode, shift, self.is_dir));
        }
        let run = Some(self.run.is_active()).filter(|r| !self.is_dir && *r != properties::can_run(self.mode));
        Some(properties::change(self.mode, wanted, run, self.is_dir)).filter(|m| *m != self.mode)
    }

    /// Show the mode as picked. Returns whether it changed.
    fn refresh(&self) -> bool {
        let new = self.changed();
        self.text.set_text(&properties::mode_text(new.unwrap_or(self.mode)));
        new.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_with_every_byte() {
        assert_eq!(size_text(5), "5 bytes");
        assert_eq!(size_text(15_133_176), "15.1 MB (15,133,176 bytes)");
        assert_eq!(size_text(1000), "1.0 KB (1,000 bytes)");
    }
}
