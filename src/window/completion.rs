//! Autocomplete for the location entry: a list of matching folders under it,
//! and Tab to fill in the rest of a name.
//!
//! GTK's own `GtkEntryCompletion` is deprecated, so this is a popover with a
//! list. The entry keeps keyboard focus throughout; the list never takes it.

use crate::fileops::{self, Subfolder};
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

/// What to do with the matches.
#[derive(Clone, Copy)]
enum Then {
    /// List them, after typing or Down.
    Show,
    /// Fill in what they share, for Tab.
    Complete,
}

/// What is in a folder.
enum Contents {
    /// Still being read, and what to do once they are.
    Reading(Then),
    Read(Vec<Subfolder>),
}

/// The typed text, taken apart.
struct Typed {
    /// The folder to look in.
    folder: gio::File,
    /// The text that names it, up to the last `/`.
    dir: String,
    /// The start of a name in it.
    start: String,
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
    /// The folder being typed in, kept so that it is read only once.
    listing: RefCell<Option<(gio::File, Contents)>>,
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

    /// Where Enter goes: the folder picked in the list, else what was typed.
    pub(super) fn target(&self) -> Option<gio::File> {
        if let (Some(name), Some((folder, _))) = (self.picked(), self.listing.borrow().as_ref()) {
            return Some(folder.child(name));
        }
        let text = self.entry.text();
        let text = text.trim();
        (!text.is_empty()).then(|| fileops::parse_location(text, &self.base.borrow()))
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
            // Set by `start`, or emptied: there's nothing to complete yet.
            if !c.has_focus() || e.text().is_empty() {
                c.close();
            } else {
                c.offer(Then::Show);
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

    /// Close the list on a click in the window outside the entry. Most of it
    /// doesn't take focus, so the entry keeping it says nothing.
    fn connect_window(self: &Rc<Self>, window: &gtk::ApplicationWindow) {
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(glib::clone!(#[weak] window, move |g, _, x, y| {
            let Some(c) = weak.upgrade() else { return };
            // Clicks in the list come by here too, from its own surface.
            let in_list = g.current_event().and_then(|e| e.surface()) != window.surface();
            let in_entry = window.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|w| w == c.entry || w.is_ancestor(&c.entry));
            if !in_list && !in_entry {
                c.close();
            }
        }));
        window.add_controller(click);
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key) -> glib::Propagation {
        let open = self.popover.is_visible();
        match key {
            gdk::Key::Down | gdk::Key::KP_Down if open => self.move_pick(true),
            gdk::Key::Up | gdk::Key::KP_Up if open => self.move_pick(false),
            gdk::Key::Down | gdk::Key::KP_Down => self.offer(Then::Show),
            // Shift+Tab is ISO_Left_Tab, and still moves focus. So does Tab
            // where nothing is offered, such as in a network address.
            gdk::Key::Tab => match (self.typed(), self.picked()) {
                (Some(typed), Some(name)) => self.fill(&typed, &format!("{name}/")),
                (Some(_), None) => self.offer(Then::Complete),
                (None, _) => return glib::Propagation::Proceed,
            },
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn has_focus(&self) -> bool {
        self.entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    /// The text taken apart, if it is in a local folder. Network folders can
    /// be slow or ask for a password, so they aren't offered.
    fn typed(&self) -> Option<Typed> {
        let text = self.entry.text();
        let (dir, start) = split_typed(text.trim_start());
        let folder = fileops::parse_location(dir, &self.base.borrow());
        folder.is_native().then(|| Typed { folder, dir: dir.into(), start: start.into() })
    }

    /// Find the folders matching the text, then show or complete them. A
    /// folder not read yet is read first, off the UI thread.
    fn offer(self: &Rc<Self>, then: Then) {
        let Some(typed) = self.typed() else {
            self.close();
            return;
        };
        match &mut *self.listing.borrow_mut() {
            Some((folder, contents)) if folder.equal(&typed.folder) => match contents {
                Contents::Reading(next) => {
                    *next = then;
                    return;
                }
                Contents::Read(folders) => {
                    let hidden = shared().settings.borrow().show_hidden;
                    self.set_matches(&matching(folders, &typed.start, hidden));
                }
            },
            listing => {
                *listing = Some((typed.folder.clone(), Contents::Reading(then)));
                self.close();
                self.read(typed.folder);
                return;
            }
        }
        match then {
            Then::Show => self.show(),
            Then::Complete => self.complete(&typed),
        }
    }

    fn read(self: &Rc<Self>, folder: gio::File) {
        let Some(path) = folder.path() else { return };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let folders = gio::spawn_blocking(move || fileops::subfolders(&path)).await.unwrap_or_default();
            let Some(c) = weak.upgrade() else { return };
            let then = match c.listing.borrow_mut().as_mut() {
                Some((f, state)) if f.equal(&folder) => match std::mem::replace(state, Contents::Read(folders)) {
                    Contents::Reading(then) => then,
                    Contents::Read(_) => return, // left and came back: an earlier read got here first
                },
                _ => return, // another folder is being typed by now
            };
            if c.has_focus() {
                c.offer(then);
            }
        });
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

    /// Move the pick a row down or up, wrapping round. The spot after the last
    /// row stands for "nothing picked", as GTK unselects when given it.
    fn move_pick(&self, down: bool) {
        let none = self.matches.n_items();
        let step = if down { 1 } else { none }; // `none` steps on is one step back
        let next = (self.selection.selected().min(none) + step) % (none + 1);
        self.selection.set_selected(next);
        if next != none {
            self.scroll_to(next);
        }
    }

    /// An action, as `scroll_to()` needs GTK 4.12 (see `Win::scroll_to_selection`).
    fn scroll_to(&self, pos: u32) {
        let _ = self.list.activate_action("list.scroll-to-item", Some(&pos.to_variant()));
    }

    fn picked(&self) -> Option<glib::GString> {
        self.selection.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string())
    }

    /// Tab with nothing picked: fill in the only match, or as much as all share.
    fn complete(&self, typed: &Typed) {
        let names: Vec<glib::GString> = (0..self.matches.n_items()).filter_map(|i| self.matches.string(i)).collect();
        let filled = match names.as_slice() {
            [] => return self.entry.error_bell(),
            [only] => format!("{only}/"),
            _ => shared_start(&names),
        };
        if filled.chars().count() > typed.start.chars().count() {
            self.fill(typed, &filled);
        } else {
            self.show();
        }
    }

    /// Put `name` in place of the start typed. The change offers what comes next.
    fn fill(&self, typed: &Typed, name: &str) {
        self.entry.set_text(&format!("{}{name}", typed.dir));
        self.entry.set_position(-1);
    }
}

/// Split typed text into the folder, up to its last `/`, and the start of a name in it.
fn split_typed(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('/').map_or(0, |i| i + 1))
}

/// The names beginning with `start`, ignoring case. Folders the window hides
/// only count when the setting shows them, or on typing a dot.
fn matching<'a>(folders: &'a [Subfolder], start: &str, show_hidden: bool) -> Vec<&'a str> {
    let show_hidden = show_hidden || start.starts_with('.');
    let start = start.to_lowercase();
    folders
        .iter()
        .filter(|f| (show_hidden || !f.hidden) && f.name.to_lowercase().starts_with(&start))
        .map(|f| f.name.as_str())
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
    fn matches_ignore_case_and_skip_hidden_folders() {
        let names = [("Documents", false), ("Downloads", false), ("Music", false), ("Secret", true), (".config", true)]
            .map(|(name, hidden)| Subfolder { name: name.into(), hidden });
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
