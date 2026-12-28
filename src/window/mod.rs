//! The main Rusty window: its state, its constructor and the helpers the
//! rest of the window shares.
//!
//! The rest of the window lives in submodules, all as `impl Win` blocks:
//! `layout` (building the widgets), `signals` (hooking them up, clicks and
//! activations), `navigation` (history, breadcrumbs, location, folder watch),
//! `completion` (autocomplete for the typed location),
//! `listing` (loading, sorting, filter and status bar), `banner`, `views`
//! (tiles, details list, thumbnails, drag source), `pane` (sidebar),
//! `personalize` (accent/mode popover), `chats` (the recent chats panel),
//! `menus`, `actions`, `clipboard`, `launch` (running programs), `properties`,
//! `ai`, `smart_drop` and `picker` (the window as an open or save dialog).

mod actions;
mod app_actions;
mod ai;
mod ai_settings;
mod banner;
mod chats;
mod clipboard;
mod completion;
mod launch;
mod layout;
mod listing;
mod menus;
mod navigation;
mod pane;
mod personalize;
pub mod picker;
mod properties;
mod signals;
mod smart_drop;
mod updates;
mod views;

use crate::fileops::{self, FileItem};
use crate::settings::{SortKey, View};
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

pub use app_actions::register_app_actions;

/// Which items to select once a folder (re)loads.
pub enum Select {
    /// Keep whatever is selected now (by name).
    Keep,
    /// Select exactly these names (empty: nothing).
    Names(HashSet<String>),
}

impl Select {
    pub fn none() -> Self {
        Select::Names(HashSet::new())
    }

    pub fn one(name: impl Into<String>) -> Self {
        Select::Names(HashSet::from([name.into()]))
    }
}

#[derive(Default)]
struct State {
    back: Vec<gio::File>,
    fwd: Vec<gio::File>,
    /// Bumped on every load so late results from an older load are ignored.
    generation: u64,
    monitor: Option<gio::FileMonitor>,
    reload_src: Option<glib::SourceId>,
    thumbs: HashMap<String, Option<gdk::Texture>>,
    pane_buttons: Vec<(gtk::Button, Option<gio::File>)>,
    /// The pane's "Recent chats" row, lit while the panel is open.
    chats_button: Option<gtk::Button>,
    /// Bumped on every chats refresh so a slower, older one is ignored.
    chats_gen: u64,
}

pub struct Win {
    pub window: gtk::ApplicationWindow,
    app: gtk::Application,
    cur: RefCell<gio::File>,
    heading: gtk::Label,
    crumbs: gtk::Box,
    crumb_stack: gtk::Stack,
    loc_entry: gtk::Entry,
    completion: Rc<completion::Completion>,
    search_revealer: gtk::Revealer,
    search: gtk::SearchEntry,
    btn_search: gtk::ToggleButton,
    btn_tiles: gtk::ToggleButton,
    btn_list: gtk::ToggleButton,
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    selection: gtk::MultiSelection,
    grid: gtk::GridView,
    details: gtk::ColumnView,
    /// Details columns by sort key; clicking a header sorts the folder.
    sort_cols: Vec<(SortKey, gtk::ColumnViewColumn)>,
    /// Set while we move the header arrow ourselves, so it isn't taken as a click.
    syncing_header: Cell<bool>,
    /// Filled by the header sorters with the key of the primary column.
    sort_probe: Rc<Cell<Option<SortKey>>>,
    view_stack: gtk::Stack,
    empty: gtk::Label,
    ctx_popover: gtk::PopoverMenu,
    banner_revealer: gtk::Revealer,
    banner_box: gtk::Box,
    banner: gtk::Label,
    /// "Stop" in the banner; `ai.rs` wires it to the running search.
    banner_stop: gtk::Button,
    status: gtk::Label,
    free: gtk::Label,
    pane: gtk::Box,
    chats_revealer: gtk::Revealer,
    chats_list: gtk::Box,
    /// The Smart drop target, shown while something is dragged over the window.
    smart_zone: gtk::Revealer,
    swatches: RefCell<Vec<(gtk::Button, crate::settings::Accent)>>,
    volume_monitor: gio::VolumeMonitor,
    /// Set when this window is an open or save dialog (see picker.rs).
    pick: Option<picker::Picker>,
    banner_gen: Rc<Cell<u64>>,
    /// Typed per-cell data for the tile and list factories (see views.rs).
    cells: views::Cells,
    st: RefCell<State>,
}

fn item_of(obj: &glib::Object) -> Option<FileItem> {
    obj.downcast_ref::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<FileItem>().clone())
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

fn clear_box(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn file_name(f: &gio::File) -> Option<String> {
    f.basename().map(|b| b.to_string_lossy().into_owned())
}

/// Show a context popover at (`x`, `y`) on `parent`, and unparent it once closed.
fn popup_at(pop: &gtk::Popover, parent: &impl IsA<gtk::Widget>, x: f64, y: f64) {
    pop.set_parent(parent);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

/// The icon for a content type, as the "Full-colour icons" setting wants it.
fn content_icon(ctype: &str) -> gio::Icon {
    if shared().settings.borrow().full_colour_icons {
        gio::content_type_get_icon(ctype)
    } else {
        gio::content_type_get_symbolic_icon(ctype)
    }
}

/// Every open window.
fn all_windows() -> Vec<Rc<Win>> {
    shared().windows.borrow().clone()
}

impl Win {
    pub fn new(app: &gtk::Application, folder: Option<gio::File>, select: Select) -> Rc<Self> {
        Self::create(app, folder, select, None)
    }

    fn create(app: &gtk::Application, folder: Option<gio::File>, select: Select, pick: Option<picker::Picker>) -> Rc<Self> {
        let (w, h, view) = {
            let sh = shared();
            let s = sh.settings.borrow();
            (s.window.0, s.window.1, s.view)
        };
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Rusty")
            .default_width(w)
            .default_height(h)
            .icon_name("rusty")
            .build();
        window.add_css_class("rusty");
        let folder = folder.unwrap_or_else(|| gio::File::for_path(glib::home_dir()));

        let win = Rc::new_cyclic(|weak: &Weak<Win>| Self::build(app, window, weak, folder.clone(), pick));
        win.init_actions();
        if win.pick.is_none() {
            win.init_ai();
            win.init_smart_drop();
        }
        win.install_view_shortcuts();
        win.connect_signals();
        win.apply_view(view);
        win.sync_sort_header();
        win.connect_sort_header();
        win.build_pane();
        win.navigate(folder, false, select);
        win.connect_picker();
        win
    }

    fn weak(self: &Rc<Self>) -> Weak<Self> {
        Rc::downgrade(self)
    }

    fn cur(&self) -> gio::File {
        self.cur.borrow().clone()
    }

    fn in_trash(&self) -> bool {
        self.cur().uri_scheme().as_deref() == Some("trash")
    }

    // ------------------------------------------------------------ view helpers
    /// The file view (tiles or details) that holds keyboard focus, if any.
    fn focused_view(&self) -> Option<gtk::Widget> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        [self.grid.upcast_ref::<gtk::Widget>(), self.details.upcast_ref()]
            .into_iter()
            .find(|v| focus.is_ancestor(*v) || &focus == *v)
            .cloned()
    }


    fn apply_view(&self, view: View) {
        shared().settings.borrow_mut().view = view;
        let btn = match view {
            View::Tiles => &self.btn_tiles,
            View::List => &self.btn_list,
        };
        if !btn.is_active() {
            btn.set_active(true);
        }
        if self.view_stack.visible_child_name().as_deref() != Some("empty") {
            self.view_stack.set_visible_child_name(view.page());
        }
        self.focus_view();
    }

    fn focus_view(&self) {
        match shared().settings.borrow().view {
            View::Tiles => self.grid.grab_focus(),
            View::List => self.details.grab_focus(),
        };
    }

    fn selected_items(&self) -> Vec<FileItem> {
        let bs = self.selection.selection();
        (0..bs.size())
            .filter_map(|i| self.selection.item(bs.nth(i as u32)).as_ref().and_then(item_of))
            .collect()
    }

    fn selected_names(&self) -> HashSet<String> {
        self.selected_items().into_iter().map(|i| i.name).collect()
    }

    // ------------------------------------------------------------ background work
    /// Run blocking file work off the UI thread, then report and reload.
    fn run_op(self: &Rc<Self>, work: impl FnOnce() -> Vec<String> + Send + 'static, done_msg: String, select: Select) {
        let w = self.weak();
        glib::spawn_future_local(async move {
            let errs = gio::spawn_blocking(work).await.unwrap_or_else(|_| vec!["The operation failed".into()]);
            let Some(s) = w.upgrade() else { return };
            match errs.first() {
                Some(first) => {
                    let more = if errs.len() > 1 { format!(" (+{} more)", errs.len() - 1) } else { String::new() };
                    s.show_banner(&format!("{first}{more}"), true);
                }
                None => s.show_banner(&done_msg, false),
            }
            s.load(select);
        });
    }
}
