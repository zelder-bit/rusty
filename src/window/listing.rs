//! Loading a folder and showing its items: sorting, the sort header,
//! the filter, the empty page and the status bar.

use super::{Select, Win, app_actions, item_of, plural};
use crate::fileops::{self, FileItem};
use crate::settings::SortKey;
use crate::shared;

use gtk::{gio, glib, prelude::*};
use std::collections::HashSet;
use std::rc::Rc;

impl Win {
    pub(super) fn load(self: &Rc<Self>, select: Select) {
        // A reload keeps the scroll spot; naming items to select (Show in
        // folder, going up, a rename) also brings them into view.
        let (want, reveal) = match select {
            Select::Keep => (self.selected_names(), false),
            Select::Names(n) => (n, true),
        };
        let generation = {
            let mut st = self.st.borrow_mut();
            st.generation += 1;
            st.generation
        };
        let folder = self.cur();
        self.free.set_text("");
        let uri = folder.uri().to_string();
        let w = self.weak();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || fileops::list_dir(&uri)).await;
            let Some(s) = w.upgrade() else { return };
            if s.st.borrow().generation != generation {
                return;
            }
            let Ok((items, err, free)) = res else { return };
            s.load_done(folder, items, err, free, want, reveal);
        });
    }

    fn load_done(
        self: &Rc<Self>,
        folder: gio::File,
        items: Vec<FileItem>,
        err: Option<glib::Error>,
        free: Option<u64>,
        want: HashSet<String>,
        reveal: bool,
    ) {
        if let Some(e) = &err {
            if e.matches(gio::IOErrorEnum::NotMounted) {
                self.mount_and_reload(&folder);
                return;
            }
            let hint = if folder.uri_scheme().as_deref() != Some("file") && e.matches(gio::IOErrorEnum::NotSupported) {
                " (install the gvfs package for Trash and network locations)"
            } else {
                ""
            };
            self.show_banner(&format!("Can't open “{}”: {}{hint}", Self::folder_label(&folder), e.message()), true);
        }
        self.free.set_text(&free.map(|f| format!("{} free", fileops::human_size(f))).unwrap_or_default());
        let selected_any = self.set_items(items, &want);
        if selected_any && self.window.is_active() {
            self.focus_view();
        }
        if selected_any && reveal {
            self.scroll_to_selection();
        }
        self.update_empty();
    }

    /// Network places (smb://, sftp://…) need mounting before they can be listed.
    fn mount_and_reload(self: &Rc<Self>, folder: &gio::File) {
        let op = gtk::MountOperation::new(Some(&self.window));
        let w = self.weak();
        folder.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), gio::Cancellable::NONE, move |r| {
            let Some(s) = w.upgrade() else { return };
            match r {
                Ok(()) => {
                    s.load(Select::none());
                    s.build_pane();
                }
                Err(e) => s.show_banner(&format!("Couldn't connect: {}", e.message()), true),
            }
        });
    }

    /// Sort `items`, show them, and select the ones named in `select`.
    /// Returns whether anything was selected.
    /// Only the items that differ from what's shown are swapped, so the
    /// views keep their scroll spot (and their tiles) across a reload;
    /// replacing every item would send them back to the top.
    fn set_items(&self, mut items: Vec<FileItem>, select: &HashSet<String>) -> bool {
        sort_items(&mut items);
        let old: Vec<FileItem> = (0..self.store.n_items()).filter_map(|i| self.store.item(i).as_ref().and_then(item_of)).collect();
        let (pos, removed, added) = changed_span(&old, &items);
        let objs: Vec<glib::BoxedAnyObject> =
            items[pos..pos + added].iter().cloned().map(glib::BoxedAnyObject::new).collect();
        if removed > 0 || added > 0 {
            // If the focused tile is replaced, GTK hands focus to the first
            // tile and scrolls up to it. Park focus outside the view meanwhile
            // and give it back after: the view refocuses its own focus spot,
            // which GTK has moved to where the replaced tile was. (Not for a
            // whole new listing, such as another folder: that starts at the top.)
            let focused_view = self.focused_view().filter(|_| removed < old.len());
            if focused_view.is_some() {
                gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
            }
            self.store.splice(pos as u32, removed as u32, &objs);
            if let Some(v) = focused_view {
                v.grab_focus();
            }
        }
        // Kept items remember their old selection, so set all of it.
        let n = self.selection.n_items();
        let want = gtk::Bitset::new_empty();
        for i in 0..n {
            if let Some(it) = self.selection.item(i).as_ref().and_then(item_of) {
                if select.contains(&it.name) {
                    want.add(i);
                }
            }
        }
        let any = !want.is_empty();
        self.selection.set_selection(&want, &gtk::Bitset::new_range(0, n));
        any
    }

    /// Scroll both views so the first selected item is in sight. Uses the
    /// `list.scroll-to-item` action rather than `scroll_to()`, which needs
    /// GTK 4.12; Rusty supports 4.8. The views keep the spot as an anchor,
    /// so this works before they are laid out, and for the hidden view too,
    /// so switching between Tiles and Details later still shows the item.
    pub(super) fn scroll_to_selection(&self) {
        let bs = self.selection.selection();
        if bs.is_empty() {
            return;
        }
        let pos = bs.minimum();
        // The grid view handles the action itself; the details view keeps its
        // rows in an inner list view, which is where the action lives.
        let details_list = std::iter::successors(self.details.first_child(), |w| w.next_sibling())
            .find(|w| w.is::<gtk::ListView>());
        let targets = [Some(self.grid.clone().upcast::<gtk::Widget>()), details_list];
        for w in targets.into_iter().flatten() {
            let _ = w.activate_action("list.scroll-to-item", Some(&pos.to_variant()));
        }
    }

    pub(super) fn resort(&self) {
        let items = (0..self.store.n_items()).filter_map(|i| self.store.item(i).as_ref().and_then(item_of)).collect();
        let keep = self.selected_names();
        self.set_items(items, &keep);
        self.sync_sort_header();
    }

    /// Show the current sort key and direction as the header arrow.
    pub(super) fn sync_sort_header(&self) {
        let (key, rev) = {
            let sh = shared();
            let s = sh.settings.borrow();
            (s.sort, s.sort_reverse)
        };
        let col = self.sort_cols.iter().find(|(k, _)| *k == key).map(|(_, c)| c);
        let order = if rev { gtk::SortType::Descending } else { gtk::SortType::Ascending };
        self.syncing_header.set(true);
        self.details.sort_by_column(col, order);
        self.syncing_header.set(false);
    }

    /// Header clicks: a new column sorts descending, the same column again flips it.
    pub(super) fn connect_sort_header(self: &Rc<Self>) {
        let Some(sorter) = self.details.sorter() else { return };
        let weak = self.weak();
        sorter.connect_changed(move |sorter, _| {
            let Some(s) = weak.upgrade() else { return };
            if s.syncing_header.get() {
                return;
            }
            // The view sorter asks the primary column's sorter first, and
            // ours always answer, so one compare tells which header was clicked.
            s.sort_probe.set(None);
            // (Two distinct objects: GTK short-cuts comparing an item with itself.)
            let (a, b) = (glib::Object::new::<glib::Object>(), glib::Object::new::<glib::Object>());
            sorter.compare(&a, &b);
            let Some(key) = s.sort_probe.take() else {
                // Can't sort by "nothing": put the arrow back.
                s.sync_sort_header();
                return;
            };
            app_actions::sort_by(&s.app, key);
        });
    }

    pub(super) fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        self.update_empty();
    }

    fn update_empty(&self) {
        if self.selection.n_items() == 0 {
            self.empty.set_text(if !self.search.text().is_empty() {
                "No matches"
            } else if self.picker_hides_items() {
                "Nothing here can be chosen"
            } else {
                "This folder is empty"
            });
            self.view_stack.set_visible_child_name("empty");
        } else {
            let v = shared().settings.borrow().view;
            self.view_stack.set_visible_child_name(v.page());
        }
        self.update_status();
    }

    pub(super) fn update_status(&self) {
        let n = self.selection.n_items() as usize;
        let sel = self.selected_items();
        let mut txt = plural(n, "item");
        if !sel.is_empty() {
            let size: u64 = sel.iter().filter(|i| !i.is_dir).map(|i| i.size).sum();
            txt += &format!("   ·   {} selected", sel.len());
            if size > 0 {
                txt += &format!(" ({})", fileops::human_size(size));
            }
        }
        self.status.set_text(&txt);
        self.update_picker();
    }
}


/// Where `new` differs from `old`: (start, items removed there, items added there).
/// Items equal at both ends are kept as they are.
fn changed_span(old: &[FileItem], new: &[FileItem]) -> (usize, usize, usize) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    (head, old.len() - head - tail, new.len() - head - tail)
}

/// Folders first, each group ordered by the current sort settings.
fn sort_items(items: &mut Vec<FileItem>) {
    let (key, rev) = {
        let sh = shared();
        let s = sh.settings.borrow();
        (s.sort, s.sort_reverse)
    };
    let sort_part = |v: &mut Vec<FileItem>| {
        match key {
            SortKey::Modified => v.sort_by_cached_key(|i| (i.mtime, fileops::natural_key(&i.display))),
            SortKey::Size => v.sort_by_cached_key(|i| (i.size, fileops::natural_key(&i.display))),
            SortKey::Type => v.sort_by_cached_key(|i| (i.type_desc.to_lowercase(), fileops::natural_key(&i.display))),
            SortKey::Name => v.sort_by_cached_key(|i| fileops::natural_key(&i.display)),
        }
        if rev {
            v.reverse();
        }
    };
    let (mut dirs, mut files): (Vec<_>, Vec<_>) = items.drain(..).partition(|i| i.is_dir);
    sort_part(&mut dirs);
    sort_part(&mut files);
    items.extend(dirs);
    items.extend(files);
}
