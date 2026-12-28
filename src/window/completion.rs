//! Autocomplete for the location entry: a list of matching folders under it,
//! and Tab to fill in the rest of a name.
//!
//! GTK's own `GtkEntryCompletion` is deprecated, so this is a popover with a
//! list. The entry keeps keyboard focus throughout; the list never takes it.

use crate::fileops;
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The folder whose subfolders are being offered.
struct Listing {
    folder: gio::File,
    /// Its subfolders' names, or `None` while they are still being read.
    names: Option<Vec<String>>,
}

pub(super) struct Completion {
    entry: gtk::Entry,
    popover: gtk::Popover,
    list: gtk::ListView,
    /// The names on offer, as shown in the list.
    matches: gtk::StringList,
    selection: gtk::SingleSelection,
    /// The folder the window shows; names typed on their own are looked up here.
    base: RefCell<gio::File>,
    /// Kept while typing within one folder, so it is read only once.
    listing: RefCell<Option<Listing>>,
    /// Tab was pressed before the folder was read: complete once it is.
    tab_waiting: Cell<bool>,
}

impl Completion {
    pub(super) fn new(entry: &gtk::Entry, window: &gtk::ApplicationWindow, base: gio::File) -> Rc<Self> {
        let matches = gtk::StringList::new(&[]);
        // Nothing is picked until an arrow key does it, so Enter goes to what was typed.
        let selection = gtk::SingleSelection::builder().autoselect(false).can_unselect(true).model(&matches).build();
        let list = gtk::ListView::builder().model(&selection).can_focus(false).build();
        list.remove_css_class("view"); // the modes draw the file area's backdrop on it
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(280)
            .child(&list)
            .build();
        let popover = gtk::Popover::builder()
            .autohide(false)
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .halign(gtk::Align::Start)
            .child(&scroll)
            .build();
        popover.add_css_class("completions");
        popover.set_parent(entry);

        let c = Rc::new(Completion {
            entry: entry.clone(),
            popover,
            list,
            matches,
            selection,
            base: RefCell::new(base),
            listing: RefCell::new(None),
            tab_waiting: Cell::new(false),
        });
        c.list.set_factory(Some(&c.row_factory()));
        c.connect_entry();
        c.connect_window(window);
        c
    }

    /// Start editing: fill in the path of `folder`, offering nothing until it's changed.
    pub(super) fn start(&self, folder: &gio::File) {
        self.base.replace(folder.clone());
        self.entry.set_text(&folder.parse_name());
        self.close();
        // Folders may have come and gone since last time.
        self.listing.replace(None);
    }

    /// The folder picked in the list, if any.
    pub(super) fn picked(&self) -> Option<gio::File> {
        let name = self.picked_name()?;
        Some(self.listing.borrow().as_ref()?.folder.child(name))
    }

    /// Hide the list. Returns whether it was open.
    pub(super) fn close(&self) -> bool {
        let open = self.popover.is_visible();
        self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        self.popover.popdown();
        open
    }

    /// Detach from the entry, when the window closes.
    pub(super) fn unparent(&self) {
        self.popover.unparent();
    }

    fn row_factory(self: &Rc<Self>) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let label = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
            // Not the list's single-click-activate: that also picks whatever
            // the pointer happens to rest on, and Enter would then go there.
            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(#[strong] weak, #[weak] item, move |_, _, _, _| {
                if let Some(c) = weak.upgrade() {
                    c.selection.set_selected(item.position());
                    c.entry.emit_activate();
                }
            }));
            label.add_controller(click);
            item.set_child(Some(&label));
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let (Some(name), Some(label)) =
                (item.item().and_downcast::<gtk::StringObject>(), item.child().and_downcast::<gtk::Label>())
            {
                label.set_text(&name.string());
            }
        });
        factory
    }

    fn connect_entry(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(glib::clone!(#[strong] weak, move |e| {
            let Some(c) = weak.upgrade() else { return };
            c.tab_waiting.set(false);
            // Set by `start`, or emptied: there's nothing to complete yet.
            if !c.has_focus() || e.text().is_empty() {
                c.close();
            } else if c.refresh() {
                c.show();
            }
        }));

        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(#[strong] weak, move |_| {
            if let Some(c) = weak.upgrade() {
                c.close();
            }
        }));
        self.entry.add_controller(focus);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
            Some(c) if !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) => c.on_key(key),
            _ => glib::Propagation::Proceed,
        });
        self.entry.add_controller(keys);
    }

    /// Close the list on a click anywhere else in the window. Most of it
    /// doesn't take focus, so the entry keeping it says nothing.
    fn connect_window(self: &Rc<Self>, window: &gtk::ApplicationWindow) {
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(glib::clone!(#[weak] window, move |g, _, _, _| {
            // Clicks in the list come by here too, from its own surface.
            let in_window = g.current_event().and_then(|e| e.surface()) == window.surface();
            if let Some(c) = weak.upgrade().filter(|_| in_window) {
                c.close();
            }
        }));
        window.add_controller(click);
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key) -> glib::Propagation {
        match key {
            // Shift+Tab is ISO_Left_Tab, and still moves focus. So does Tab
            // where there is nothing to offer, such as a network address.
            gdk::Key::Tab if self.typed().is_some() => {
                // Refreshing would undo the pick, and with one there's no need to.
                if self.picked_name().is_some() || self.refresh() {
                    self.complete();
                } else {
                    self.tab_waiting.set(true);
                }
            }
            gdk::Key::Down | gdk::Key::KP_Down if self.popover.is_visible() => self.move_pick(1),
            gdk::Key::Up | gdk::Key::KP_Up if self.popover.is_visible() => self.move_pick(-1),
            gdk::Key::Down | gdk::Key::KP_Down => {
                if self.refresh() {
                    self.show();
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn has_focus(&self) -> bool {
        self.entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    /// The local folder being typed in, the text that names it, and the start
    /// of the name after that. Network folders can be slow or ask for a
    /// password, so they aren't offered.
    fn typed(&self) -> Option<(gio::File, String, String)> {
        let text = self.entry.text();
        let (dir, start) = split_typed(&text);
        let folder = fileops::parse_location(dir, &self.base.borrow());
        folder.is_native().then(|| (folder, dir.to_string(), start.to_string()))
    }

    /// Bring the matches up to date with the text. Returns whether they are:
    /// a folder not read yet is read first, and `listed` carries on from there.
    fn refresh(self: &Rc<Self>) -> bool {
        let Some((folder, _, start)) = self.typed() else {
            self.set_matches(&[]);
            return true;
        };
        if let Some(l) = self.listing.borrow().as_ref().filter(|l| l.folder.equal(&folder)) {
            let Some(names) = &l.names else { return false };
            let hidden = shared().settings.borrow().show_hidden;
            self.set_matches(&matching(names, &start, hidden));
            return true;
        }
        self.close();
        self.set_matches(&[]);
        self.listing.replace(Some(Listing { folder: folder.clone(), names: None }));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(path) = folder.path() else { return };
            let names = gio::spawn_blocking(move || fileops::subfolder_names(&path)).await.unwrap_or_default();
            if let Some(c) = weak.upgrade() {
                c.listed(&folder, names);
            }
        });
        false
    }

    fn listed(self: &Rc<Self>, folder: &gio::File, names: Vec<String>) {
        match self.listing.borrow_mut().as_mut() {
            Some(l) if l.folder.equal(folder) => l.names = Some(names),
            _ => return, // another folder is being typed by now
        }
        if !self.has_focus() || !self.refresh() {
            return;
        }
        if self.tab_waiting.take() {
            self.complete();
        } else {
            self.show();
        }
    }

    fn set_matches(&self, names: &[&str]) {
        self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        self.matches.splice(0, self.matches.n_items(), names);
    }

    fn show(&self) {
        if self.matches.n_items() == 0 {
            self.close();
            return;
        }
        self.popover.set_size_request(self.entry.width().min(480), -1);
        self.popover.popup();
        // Already open, it would keep its size though the matches changed.
        self.popover.queue_resize();
        self.popover.present();
        self.scroll_to(0);
    }

    /// Move the pick by one, through "nothing picked" at either end.
    fn move_pick(&self, by: i64) {
        let n = i64::from(self.matches.n_items());
        let now = match self.selection.selected() {
            gtk::INVALID_LIST_POSITION => n,
            i => i64::from(i),
        };
        let next = (now + by).rem_euclid(n + 1);
        if next == n {
            self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        } else {
            self.selection.set_selected(next as u32);
            self.scroll_to(next as u32);
        }
    }

    /// An action, as `scroll_to()` needs GTK 4.12 (see `Win::scroll_to_selection`).
    fn scroll_to(&self, pos: u32) {
        let _ = self.list.activate_action("list.scroll-to-item", Some(&pos.to_variant()));
    }

    fn picked_name(&self) -> Option<glib::GString> {
        self.selection.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string())
    }

    /// Tab: fill in the picked or only folder, or as much as all matches share.
    fn complete(&self) {
        let Some((_, dir, start)) = self.typed() else { return };
        let names: Vec<glib::GString> = (0..self.matches.n_items()).filter_map(|i| self.matches.string(i)).collect();
        let whole = self.picked_name().or_else(|| match names.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        });
        let filled = match whole {
            Some(name) => format!("{name}/"),
            None => shared_start(&names),
        };
        if filled.chars().count() > start.chars().count() {
            // Changing the text offers what comes next.
            self.entry.set_text(&format!("{dir}{filled}"));
            self.entry.set_position(-1);
        } else if names.is_empty() {
            self.entry.error_bell();
        } else {
            self.show();
        }
    }
}

/// Split typed text into the folder, up to its last `/`, and the start of a name in it.
fn split_typed(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('/').map_or(0, |i| i + 1))
}

/// The names beginning with `start`, ignoring case. Hidden ones only count
/// when asked for, by the setting or by typing the dot.
fn matching<'a>(names: &'a [String], start: &str, show_hidden: bool) -> Vec<&'a str> {
    let hidden = show_hidden || start.starts_with('.');
    let start = start.to_lowercase();
    names
        .iter()
        .map(String::as_str)
        .filter(|n| (hidden || !n.starts_with('.')) && n.to_lowercase().starts_with(&start))
        .collect()
}

/// The longest start all `names` have in common, ignoring case, spelled as in the first.
fn shared_start(names: &[impl AsRef<str>]) -> String {
    let Some((first, rest)) = names.split_first() else { return String::new() };
    let mut rest: Vec<_> = rest.iter().map(|n| n.as_ref().chars()).collect();
    first
        .as_ref()
        .chars()
        .take_while(|c| rest.iter_mut().all(|r| r.next().is_some_and(|x| x.to_lowercase().eq(c.to_lowercase()))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_splits_at_the_last_slash() {
        assert_eq!(split_typed("/home/ben/Do"), ("/home/ben/", "Do"));
        assert_eq!(split_typed("/home/"), ("/home/", ""));
        assert_eq!(split_typed("Do"), ("", "Do"));
        assert_eq!(split_typed("/h"), ("/", "h"));
    }

    #[test]
    fn matches_ignore_case_and_hide_dotfolders() {
        let names = ["Documents", "Downloads", "Music", ".config", ".cache"].map(String::from);
        assert_eq!(matching(&names, "do", false), ["Documents", "Downloads"]);
        assert_eq!(matching(&names, "", false), ["Documents", "Downloads", "Music"]);
        assert_eq!(matching(&names, "", true).len(), 5);
        assert_eq!(matching(&names, ".co", false), [".config"]);
        assert!(matching(&names, "x", true).is_empty());
    }

    #[test]
    fn tab_fills_in_what_all_matches_share() {
        assert_eq!(shared_start(&["Documents", "Downloads"]), "Do");
        assert_eq!(shared_start(&["Projects", "projector"]), "Project");
        assert_eq!(shared_start(&["été", "Étage"]), "ét");
        assert_eq!(shared_start(&["Music"]), "Music");
        assert_eq!(shared_start(&[""; 0]), "");
    }
}
