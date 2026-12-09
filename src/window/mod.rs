//! The main Rusty window: layout, navigation and folder loading.
//!
//! The rest of the window lives in submodules, all as `impl Win` blocks:
//! `views` (tiles, details list, thumbnails, drag source), `pane` (sidebar),
//! `personalize` (accent/mode popover), `chats` (the recent chats panel),
//! `menus`, `actions` and `clipboard`.

mod actions;
mod ai;
mod chats;
mod clipboard;
mod menus;
mod pane;
mod personalize;
mod views;

use crate::fileops::{self, FileItem};
use crate::settings::{SortKey, View};
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

pub use actions::register_app_actions;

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
    banner: gtk::Label,
    status: gtk::Label,
    free: gtk::Label,
    pane: gtk::Box,
    chats_revealer: gtk::Revealer,
    chats_list: gtk::Box,
    swatches: RefCell<Vec<(gtk::Button, crate::settings::Accent)>>,
    volume_monitor: gio::VolumeMonitor,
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

/// Every open window.
fn all_windows() -> Vec<Rc<Win>> {
    shared().windows.borrow().clone()
}

impl Win {
    pub fn new(app: &gtk::Application, folder: Option<gio::File>, select: Select) -> Rc<Self> {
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

        let win = Rc::new_cyclic(|weak: &Weak<Win>| Self::build(app, window, weak, folder.clone()));
        win.init_actions();
        win.init_ai();
        win.install_view_shortcuts();
        win.connect_signals();
        win.apply_view(view);
        win.sync_sort_header();
        win.connect_sort_header();
        win.build_pane();
        win.navigate(folder, false, select);
        win
    }

    fn build(app: &gtk::Application, window: gtk::ApplicationWindow, weak: &Weak<Win>, folder: gio::File) -> Self {
        // ---------------- header bar
        let hb = gtk::HeaderBar::new();
        hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if shared().settings.borrow().system_titlebar {
            // Let xfwm4 draw the frame so it matches the XFCE window theme;
            // the bar becomes a plain toolbar inside the window.
            hb.set_show_title_buttons(false);
            root.append(&hb);
        } else {
            window.set_titlebar(Some(&hb));
        }
        for (icon, tip, action) in [
            ("go-previous-symbolic", "Back (Alt+Left)", "win.back"),
            ("go-next-symbolic", "Forward (Alt+Right)", "win.forward"),
            ("go-up-symbolic", "Up (Alt+Up)", "win.up"),
        ] {
            let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).action_name(action).valign(gtk::Align::Center).build();
            b.add_css_class("nav");
            if action == "win.up" {
                b.add_css_class("up");
            }
            hb.pack_start(&b);
        }

        let more = gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Menu").build();
        more.set_menu_model(Some(&menus::main_menu()));
        hb.pack_end(&more);

        let persona = gtk::MenuButton::builder().tooltip_text("Personalize").build();
        persona.set_child(Some(&personalize::glyph()));
        hb.pack_end(&persona);

        let btn_list = gtk::ToggleButton::builder().icon_name("view-list-symbolic").tooltip_text("Details (Ctrl+2)").build();
        let btn_tiles = gtk::ToggleButton::builder().icon_name("view-grid-symbolic").tooltip_text("Tiles (Ctrl+1)").build();
        btn_list.set_group(Some(&btn_tiles));
        hb.pack_end(&btn_list);
        hb.pack_end(&btn_tiles);
        let btn_search = gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text("Search (Ctrl+F)").build();
        hb.pack_end(&btn_search);

        // ---------------- body: pane | main
        let body = gtk::Box::builder().vexpand(true).build();
        root.append(&body);
        window.set_child(Some(&root));

        let pane_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(220)
            .hexpand(false)
            .build();
        pane_scroll.add_css_class("pane");
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane_scroll.set_child(Some(&pane));
        body.append(&pane_scroll);

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        main.add_css_class("main");
        // The recent chats panel floats over the left edge of the main area,
        // right beside the pane.
        let overlay = gtk::Overlay::builder().hexpand(true).child(&main).build();
        let (chats_revealer, chats_list) = chats::build_panel(weak);
        overlay.add_overlay(&chats_revealer);
        body.append(&overlay);

        let heading = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        heading.add_css_class("heading");
        main.append(&heading);

        let crumb_stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        crumb_stack.add_css_class("crumbs");
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let crumb_scroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&crumbs)
            .build();
        crumb_stack.add_named(&crumb_scroll, Some("crumbs"));
        let loc_entry = gtk::Entry::builder()
            .placeholder_text("Type a location, e.g. ~/Documents or smb://server/share")
            .build();
        crumb_stack.add_named(&loc_entry, Some("entry"));
        main.append(&crumb_stack);

        let search_revealer = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideDown).build();
        let sbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sbox.add_css_class("searchbar");
        let search = gtk::SearchEntry::builder().hexpand(true).placeholder_text("Filter this folder").build();
        search.set_key_capture_widget(Some(&window));
        sbox.append(&search);
        search_revealer.set_child(Some(&sbox));
        main.append(&search_revealer);

        // ---------------- models
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let filter = {
            let weak = weak.clone();
            gtk::CustomFilter::new(move |obj| {
                let Some(it) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return false };
                let it = it.borrow::<FileItem>();
                if it.hidden && !shared().settings.borrow().show_hidden {
                    return false;
                }
                let Some(s) = weak.upgrade() else { return true };
                let q = s.search.text().trim().to_lowercase();
                q.is_empty() || it.display.to_lowercase().contains(&q)
            })
        };
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selection = gtk::MultiSelection::new(Some(filtered));

        // ---------------- views
        let grid = gtk::GridView::builder()
            .model(&selection)
            .factory(&views::tile_factory(weak))
            .max_columns(40)
            .enable_rubberband(true)
            .build();
        grid.add_css_class("tiles");
        let grid_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&grid)
            .build();

        let details = gtk::ColumnView::builder().model(&selection).enable_rubberband(true).build();
        details.add_css_class("details");
        let sort_probe = Rc::new(Cell::new(None));
        let sort_cols = views::add_detail_columns(&details, weak, &sort_probe);
        let list_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .margin_start(18)
            .margin_end(18)
            .child(&details)
            .build();

        let empty = gtk::Label::new(Some("This folder is empty"));
        empty.add_css_class("empty-label");

        let view_stack = gtk::Stack::builder().vexpand(true).transition_type(gtk::StackTransitionType::Crossfade).build();
        view_stack.add_css_class("view");
        view_stack.add_named(&grid_scroll, Some(View::Tiles.page()));
        view_stack.add_named(&list_scroll, Some(View::List.page()));
        view_stack.add_named(&empty, Some("empty"));
        main.append(&view_stack);

        let ctx_popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
        ctx_popover.set_has_arrow(false);
        ctx_popover.set_halign(gtk::Align::Start);
        ctx_popover.set_parent(&view_stack);

        // ---------------- banner + status
        let banner_revealer = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideUp).build();
        let banner = gtk::Label::builder().xalign(0.0).wrap(true).build();
        banner.add_css_class("banner");
        banner_revealer.set_child(Some(&banner));
        main.append(&banner_revealer);

        let sb = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sb.add_css_class("statusbar");
        let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let free = gtk::Label::builder().xalign(1.0).build();
        sb.append(&status);
        sb.append(&free);
        main.append(&sb);

        let win = Win {
            window,
            app: app.clone(),
            cur: RefCell::new(folder),
            heading,
            crumbs,
            crumb_stack,
            loc_entry,
            search_revealer,
            search,
            btn_search,
            btn_tiles,
            btn_list,
            store,
            filter,
            selection,
            grid,
            details,
            sort_cols,
            syncing_header: Cell::new(false),
            sort_probe,
            view_stack,
            empty,
            ctx_popover,
            banner_revealer,
            banner,
            status,
            free,
            pane,
            chats_revealer,
            chats_list,
            swatches: RefCell::new(vec![]),
            volume_monitor: gio::VolumeMonitor::get(),
            banner_gen: Rc::new(Cell::new(0)),
            cells: views::Cells::default(),
            st: RefCell::new(State::default()),
        };
        persona.set_popover(Some(&win.personalize_popover(weak)));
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

    // ------------------------------------------------------------ signals
    fn connect_signals(self: &Rc<Self>) {
        let w = self.weak();
        self.btn_tiles.connect_toggled(glib::clone!(#[strong] w, move |b| {
            let Some(s) = w.upgrade() else { return };
            if b.is_active() {
                s.apply_view(View::Tiles);
            }
        }));
        self.btn_list.connect_toggled(glib::clone!(#[strong] w, move |b| {
            let Some(s) = w.upgrade() else { return };
            if b.is_active() {
                s.apply_view(View::List);
            }
        }));
        self.btn_search.connect_toggled(glib::clone!(#[strong] w, move |b| {
            let Some(s) = w.upgrade() else { return };
            s.search_revealer.set_reveal_child(b.is_active());
            if b.is_active() {
                s.search.grab_focus();
            } else {
                if !s.search.text().is_empty() {
                    s.search.set_text("");
                }
                s.focus_view();
            }
        }));
        self.search.connect_search_changed(glib::clone!(#[strong] w, move |e| {
            let Some(s) = w.upgrade() else { return };
            if !e.text().is_empty() && !s.btn_search.is_active() {
                s.btn_search.set_active(true);
            }
            s.refilter();
        }));
        self.search.connect_stop_search(glib::clone!(#[strong] w, move |_| {
            if let Some(s) = w.upgrade() {
                s.btn_search.set_active(false);
            }
        }));
        self.search.connect_activate(glib::clone!(#[strong] w, move |_| {
            let Some(s) = w.upgrade() else { return };
            if s.selection.n_items() > 0 {
                s.selection.select_item(0, true);
                s.focus_view();
            }
        }));
        self.loc_entry.connect_activate(glib::clone!(#[strong] w, move |e| {
            if let Some(s) = w.upgrade() {
                s.on_location(&e.text());
            }
        }));
        let lk = gtk::EventControllerKey::new();
        lk.connect_key_pressed(glib::clone!(#[strong] w, move |_, key, _, _| {
            match w.upgrade() {
                Some(s) if key == gdk::Key::Escape => {
                    s.crumb_stack.set_visible_child_name("crumbs");
                    s.focus_view();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        }));
        self.loc_entry.add_controller(lk);

        self.selection.connect_selection_changed(glib::clone!(#[strong] w, move |_, _, _| {
            if let Some(s) = w.upgrade() {
                s.update_status();
            }
        }));
        self.selection.connect_items_changed(glib::clone!(#[strong] w, move |_, _, _, _| {
            if let Some(s) = w.upgrade() {
                s.update_status();
            }
        }));
        for view in [self.grid.upcast_ref::<gtk::Widget>(), self.details.upcast_ref()] {
            let w = w.clone();
            let on_activate = move |pos: u32| {
                if let Some(s) = w.upgrade() {
                    s.activate_pos(pos);
                }
            };
            if let Some(g) = view.downcast_ref::<gtk::GridView>() {
                g.connect_activate(move |_, pos| on_activate(pos));
            } else if let Some(c) = view.downcast_ref::<gtk::ColumnView>() {
                c.connect_activate(move |_, pos| on_activate(pos));
            }
        }

        let rclick = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        rclick.connect_pressed(glib::clone!(#[strong] w, move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(s) = w.upgrade() {
                s.on_right_click(x, y);
            }
        }));
        self.view_stack.add_controller(rclick);

        let lclick = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        lclick.connect_pressed(glib::clone!(#[strong] w, move |_, n, x, y| {
            let Some(s) = w.upgrade() else { return };
            if n != 1 || s.list_item_at(x, y).is_some() {
                return;
            }
            // Clicking the empty background of a view clears the selection.
            if let Some(p) = s.view_stack.pick(x, y, gtk::PickFlags::DEFAULT) {
                if p.is::<gtk::GridView>() || p.is::<gtk::ListView>() || p.is::<gtk::ColumnView>() {
                    s.selection.unselect_all();
                }
            }
        }));
        self.view_stack.add_controller(lclick);

        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        drop.connect_drop(glib::clone!(#[strong] w, move |_, value, x, y| {
            let Some(s) = w.upgrade() else { return false };
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            let dest = s
                .list_item_at(x, y)
                .and_then(|li| li.item())
                .as_ref()
                .and_then(item_of)
                .filter(|it| it.is_dir)
                .map(|it| it.location())
                .unwrap_or_else(|| s.cur());
            s.drop_files(list.files(), dest)
        }));
        self.view_stack.add_controller(drop);

        // Escape closes the recent chats panel, wherever focus is.
        let esc = gtk::EventControllerKey::new();
        esc.connect_key_pressed(glib::clone!(#[strong] w, move |_, key, _, _| {
            match w.upgrade() {
                Some(s) if key == gdk::Key::Escape && s.chats_revealer.reveals_child() => {
                    s.close_chats();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        }));
        self.window.add_controller(esc);

        // Mouse side buttons: back / forward.
        let mouse_nav = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        mouse_nav.connect_pressed(glib::clone!(#[strong] w, move |g, _, _, _| {
            let Some(s) = w.upgrade() else { return };
            match g.current_button() {
                8 => s.go_back(),
                9 => s.go_forward(),
                _ => {}
            }
        }));
        self.window.add_controller(mouse_nav);

        for sig in ["mount-added", "mount-removed", "volume-added", "volume-removed"] {
            self.volume_monitor.connect_local(sig, false, glib::clone!(#[strong] w, move |_| {
                if let Some(s) = w.upgrade() {
                    s.build_pane();
                }
                None
            }));
        }

        self.window.connect_close_request(glib::clone!(#[strong] w, move |win| {
            let sh = shared();
            if !win.is_maximized() {
                let (ww, hh) = win.default_size();
                if ww > 0 && hh > 0 {
                    sh.settings.borrow_mut().window = (ww, hh);
                }
            }
            sh.settings.borrow().save();
            if let Some(s) = w.upgrade() {
                if let Some(m) = s.st.borrow_mut().monitor.take() {
                    m.cancel();
                }
                s.ctx_popover.unparent();
                sh.windows.borrow_mut().retain(|x| !Rc::ptr_eq(x, &s));
            }
            glib::Propagation::Proceed
        }));
    }

    // ------------------------------------------------------------ navigation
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

    fn go_back(self: &Rc<Self>) {
        self.step(false);
    }

    fn go_forward(self: &Rc<Self>) {
        self.step(true);
    }

    fn go_up(self: &Rc<Self>) {
        let cur = self.cur();
        if let Some(parent) = cur.parent() {
            let select = file_name(&cur).map(Select::one).unwrap_or_else(Select::none);
            self.navigate(parent, true, select);
        }
    }

    fn folder_label(f: &gio::File) -> String {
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
        self.window.set_title(Some(&format!("{label} – Rusty")));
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

    // ------------------------------------------------------------ loading
    fn load(self: &Rc<Self>, select: Select) {
        let want = match select {
            Select::Keep => self.selected_names(),
            Select::Names(n) => n,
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
            s.load_done(folder, items, err, free, want);
        });
    }

    fn load_done(
        self: &Rc<Self>,
        folder: gio::File,
        items: Vec<FileItem>,
        err: Option<glib::Error>,
        free: Option<u64>,
        want: HashSet<String>,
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

    fn resort(&self) {
        let items = (0..self.store.n_items()).filter_map(|i| self.store.item(i).as_ref().and_then(item_of)).collect();
        let keep = self.selected_names();
        self.set_items(items, &keep);
        self.sync_sort_header();
    }

    /// Show the current sort key and direction as the header arrow.
    fn sync_sort_header(&self) {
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
    fn connect_sort_header(self: &Rc<Self>) {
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
            actions::sort_by(&s.app, key);
        });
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

    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        self.update_empty();
    }

    fn update_empty(&self) {
        if self.selection.n_items() == 0 {
            self.empty.set_text(if self.search.text().is_empty() { "This folder is empty" } else { "No matches" });
            self.view_stack.set_visible_child_name("empty");
        } else {
            let v = shared().settings.borrow().view;
            self.view_stack.set_visible_child_name(v.page());
        }
        self.update_status();
    }

    fn update_status(&self) {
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

    // ------------------------------------------------------------ input
    fn activate_pos(self: &Rc<Self>, pos: u32) {
        if let Some(it) = self.selection.item(pos).as_ref().and_then(item_of) {
            self.open_item(&it, None);
        }
    }

    fn open_item(self: &Rc<Self>, it: &FileItem, app: Option<gio::AppInfo>) {
        if it.is_dir && app.is_none() {
            self.navigate(it.location(), true, Select::none());
            return;
        }
        let ctx = WidgetExt::display(&self.window).app_launch_context();
        let r = match app {
            Some(a) => a.launch(&[it.location()], Some(&ctx)),
            None => gio::AppInfo::launch_default_for_uri(&it.location().uri(), Some(&ctx)),
        };
        if let Err(e) = r {
            self.show_banner(&format!("Couldn't open “{}”: {}", it.display, e.message()), true);
        }
    }

    fn on_right_click(self: &Rc<Self>, x: f64, y: f64) {
        let model = match self.list_item_at(x, y) {
            Some(li) if li.item().is_some() => {
                let pos = li.position();
                if !self.selection.is_selected(pos) {
                    self.selection.select_item(pos, true);
                }
                self.item_menu()
            }
            _ => {
                self.selection.unselect_all();
                self.background_menu()
            }
        };
        self.ctx_popover.set_menu_model(Some(&model));
        self.ctx_popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        self.ctx_popover.popup();
    }

    fn on_location(self: &Rc<Self>, text: &str) {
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

    /// A banner that stays until the next one (or until it's hidden).
    pub fn show_sticky_banner(&self, text: &str) {
        self.banner.set_text(text);
        self.banner.remove_css_class("error");
        self.banner_revealer.set_reveal_child(true);
        self.banner_gen.set(self.banner_gen.get() + 1); // cancels older timers
    }

    /// The once-a-day check when Rusty starts, if it's turned on.
    pub fn auto_check_updates(self: &Rc<Self>) {
        let due = {
            let sh = shared();
            let s = sh.settings.borrow();
            s.auto_update_check && crate::updates::now_secs() - s.last_update_check >= crate::updates::AUTO_CHECK_SECS
        };
        if due && crate::updates::installed_at().is_some() {
            self.check_updates(false);
        }
    }

    pub fn show_banner(&self, text: &str, error: bool) {
        self.banner.set_text(text);
        if error {
            self.banner.add_css_class("error");
        } else {
            self.banner.remove_css_class("error");
        }
        self.banner_revealer.set_reveal_child(true);
        // Only the newest banner's timer may hide it.
        let shown = self.banner_gen.get() + 1;
        self.banner_gen.set(shown);
        let latest = self.banner_gen.clone();
        let rev = self.banner_revealer.downgrade();
        let ms = if error { 5000 } else { 2500 };
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if latest.get() == shown {
                if let Some(r) = rev.upgrade() {
                    r.set_reveal_child(false);
                }
            }
        });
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
