//! Moving between folders: history, breadcrumbs, the location entry and
//! watching the shown folder for changes.

use super::{Select, Win, clear_box, file_name};
use crate::fileops;

use gtk::{gio, glib, prelude::*};
use std::rc::Rc;
use std::time::Duration;

impl Win {
    pub fn navigate(self: &Rc<Self>, folder: gio::File, record: bool, select: Select) {
        let prev = self.cur.replace(folder.clone());
        {
            let mut st = self.st.borrow_mut();
            if record && !folder.equal(&prev) {
                st.back.push(prev);
                st.fwd.clear();
            }
            st.thumbs.clear();
        }
        self.search.set_text("");
        self.btn_search.set_active(false);
        self.crumb_stack.set_visible_child_name("crumbs");
        self.load(select);
        self.update_crumbs();
        self.update_nav_actions();
        self.mark_pane();
        self.watch(&folder);
    }

    fn update_nav_actions(&self) {
        let cur = self.cur();
        let st = self.st.borrow();
        let set = |name: &str, on: bool| {
            if let Some(a) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                a.set_enabled(on);
            }
        };
        set("back", !st.back.is_empty());
        set("forward", !st.fwd.is_empty());
        set("up", cur.parent().is_some());
        let trash = cur.uri_scheme().as_deref() == Some("trash");
        set("empty-trash", trash);
        set("new-folder", !trash);
        set("new-file", !trash);
    }

    /// Move one step through history: pop from one stack, push the current folder on the other.
    fn step(self: &Rc<Self>, forward: bool) {
        let target = {
            let mut st = self.st.borrow_mut();
            let st = &mut *st;
            let (from, to) = if forward { (&mut st.fwd, &mut st.back) } else { (&mut st.back, &mut st.fwd) };
            let t = from.pop();
            if t.is_some() {
                to.push(self.cur());
            }
            t
        };
        if let Some(t) = target {
            self.navigate(t, false, Select::none());
        }
    }

    pub(super) fn go_back(self: &Rc<Self>) {
        self.step(false);
    }

    pub(super) fn go_forward(self: &Rc<Self>) {
        self.step(true);
    }

    pub(super) fn go_up(self: &Rc<Self>) {
        let cur = self.cur();
        if let Some(parent) = cur.parent() {
            let select = file_name(&cur).map(Select::one).unwrap_or_else(Select::none);
            self.navigate(parent, true, select);
        }
    }

    pub(super) fn folder_label(f: &gio::File) -> String {
        let home = gio::File::for_path(glib::home_dir());
        if f.equal(&home) {
            return "Home".into();
        }
        if f.uri_scheme().as_deref() == Some("trash") && f.parent().is_none() {
            return "Trash".into();
        }
        if f.path().is_some_and(|p| p == std::path::Path::new("/")) {
            return "File System".into();
        }
        f.query_info("standard::display-name", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            .map(|i| i.display_name().to_string())
            .unwrap_or_else(|_| fileops::base(f))
    }

    fn update_crumbs(self: &Rc<Self>) {
        let cur = self.cur();
        let label = Self::folder_label(&cur);
        self.heading.set_text(&label);
        if self.pick.is_none() {
            self.window.set_title(Some(&format!("{label} – Rusty")));
        }
        clear_box(&self.crumbs);
        let home = gio::File::for_path(glib::home_dir());
        let mut chain = vec![];
        let mut f = Some(cur);
        while let Some(x) = f {
            let stop = x.equal(&home);
            chain.push(x.clone());
            if stop {
                break;
            }
            f = x.parent();
        }
        chain.reverse();
        let n = chain.len();
        let w = self.weak();
        for (i, f) in chain.into_iter().enumerate() {
            if i > 0 {
                let sep = gtk::Label::new(Some("›"));
                sep.add_css_class("sep");
                self.crumbs.append(&sep);
            }
            let text = if i == 0 || f.equal(&home) {
                Self::folder_label(&f)
            } else {
                file_name(&f).unwrap_or_else(|| "/".into())
            };
            let b = gtk::Button::with_label(&text);
            if i == n - 1 {
                b.add_css_class("current");
            }
            b.connect_clicked(glib::clone!(#[strong] w, move |_| {
                if let Some(s) = w.upgrade() {
                    s.navigate(f.clone(), true, Select::none());
                }
            }));
            self.crumbs.append(&b);
        }
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Type a location (Ctrl+L)")
            .action_name("win.location")
            .build();
        self.crumbs.append(&edit);
    }

    /// Reload (debounced) whenever the folder changes on disk.
    fn watch(self: &Rc<Self>, folder: &gio::File) {
        if let Some(m) = self.st.borrow_mut().monitor.take() {
            m.cancel();
        }
        let Ok(m) = folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else {
            return;
        };
        let w = self.weak();
        m.connect_changed(move |_, _, _, _| {
            let Some(s) = w.upgrade() else { return };
            let mut st = s.st.borrow_mut();
            if let Some(id) = st.reload_src.take() {
                id.remove();
            }
            let w2 = w.clone();
            st.reload_src = Some(glib::timeout_add_local_once(Duration::from_millis(250), move || {
                let Some(s) = w2.upgrade() else { return };
                s.st.borrow_mut().reload_src = None;
                s.load(Select::Keep);
            }));
        });
        self.st.borrow_mut().monitor = Some(m);
    }

    pub(super) fn on_location(self: &Rc<Self>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let expanded = match text.strip_prefix('~') {
            Some(rest) => format!("{}{}", glib::home_dir().display(), rest),
            None => text.to_string(),
        };
        let f = gio::File::for_parse_name(&expanded);
        if f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) == gio::FileType::Regular {
            // A file: show its folder with the file selected.
            if let (Some(parent), Some(name)) = (f.parent(), file_name(&f)) {
                self.navigate(parent, true, Select::one(name));
            }
        } else {
            self.navigate(f, true, Select::none());
        }
        self.focus_view();
    }
}
