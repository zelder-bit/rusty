//! The main Rusty window.

use crate::dialog::{self, DialogSpec};
use crate::fileops::{self, FileItem};
use crate::integration;
use crate::style::ACCENTS;
use crate::{new_window, set_theme, shared};

use gtk::{gdk, gdk_pixbuf, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

const TILE: i32 = 132;

/// Upgrade a weak reference or bail out of the closure.
macro_rules! up {
    ($w:expr) => {
        match $w.upgrade() {
            Some(s) => s,
            None => return Default::default(),
        }
    };
    ($w:expr, $ret:expr) => {
        match $w.upgrade() {
            Some(s) => s,
            None => return $ret,
        }
    };
}

struct TileParts {
    pic: gtk::Picture,
    icon: gtk::Image,
    meta: gtk::Label,
    name: gtk::Label,
}

#[derive(Default)]
struct State {
    cur: Option<gio::File>,
    back: Vec<gio::File>,
    fwd: Vec<gio::File>,
    generation: u64,
    monitor: Option<gio::FileMonitor>,
    reload_src: Option<glib::SourceId>,
    thumbs: HashMap<String, Option<gdk::Texture>>,
    pending_select: Option<HashSet<String>>,
    pane_buttons: Vec<(gtk::Button, Option<gio::File>)>,
}

pub struct Win {
    pub window: gtk::ApplicationWindow,
    app: gtk::Application,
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
    view_stack: gtk::Stack,
    empty: gtk::Label,
    ctx_popover: gtk::PopoverMenu,
    banner_revealer: gtk::Revealer,
    banner: gtk::Label,
    status: gtk::Label,
    free: gtk::Label,
    pane: gtk::Box,
    swatches: RefCell<Vec<(gtk::Button, String)>>,
    volume_monitor: gio::VolumeMonitor,
    banner_gen: Rc<Cell<u64>>,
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

fn set_kind_class(w: &impl IsA<gtk::Widget>, kind: &str) {
    for c in w.css_classes() {
        if c.starts_with("kind-") {
            w.remove_css_class(&c);
        }
    }
    w.add_css_class(&format!("kind-{kind}"));
}

fn list_item_of(w: &gtk::Widget) -> Option<gtk::ListItem> {
    // SAFETY: "slate-li" is only ever set to a WeakRef<ListItem> in this module.
    unsafe {
        w.data::<glib::WeakRef<gtk::ListItem>>("slate-li")
            .and_then(|p| p.as_ref().upgrade())
    }
}

fn set_list_item(w: &impl IsA<gtk::Widget>, li: &gtk::ListItem) {
    unsafe { w.set_data("slate-li", li.downgrade()) };
}

fn tile_parts(w: &gtk::Widget) -> Option<&TileParts> {
    // SAFETY: only set to TileParts in tile_setup; lives as long as the widget.
    unsafe { w.data::<TileParts>("slate-parts").map(|p| &*p.as_ptr()) }
}

fn bound_uri(w: &gtk::Widget) -> Option<String> {
    unsafe { w.data::<String>("slate-uri").map(|p| p.as_ref().clone()) }
}

impl Win {
    pub fn new(app: &gtk::Application, folder: Option<gio::File>, select: Option<String>) -> Rc<Self> {
        let sh = shared();
        let (w, h, view) = {
            let s = sh.settings.borrow();
            (s.window.0, s.window.1, s.view.clone())
        };
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Rusty")
            .default_width(w)
            .default_height(h)
            .icon_name("rusty")
            .build();
        window.add_css_class("slate");

        let win = Rc::new_cyclic(|weak: &Weak<Win>| Self::build(app, window, weak.clone()));
        win.init_actions();
        win.connect_signals();
        win.apply_view(&view);
        win.st.borrow_mut().pending_select = select.map(|s| HashSet::from([s]));
        win.navigate(
            folder.unwrap_or_else(|| gio::File::for_path(glib::home_dir())),
            false,
        );
        win
    }

    fn build(app: &gtk::Application, window: gtk::ApplicationWindow, weak: Weak<Win>) -> Self {
        // ---------------- header bar
        let hb = gtk::HeaderBar::new();
        hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let system_titlebar = shared().settings.borrow().system_titlebar;
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if system_titlebar {
            // Let xfwm4 draw the frame so it matches the XFCE window theme;
            // the bar becomes a plain toolbar inside the window.
            hb.set_show_title_buttons(false);
            hb.add_css_class("toolbar-mode");
            root.append(&hb);
        } else {
            window.set_titlebar(Some(&hb));
        }
        for (icon, tip, action) in [
            ("go-previous-symbolic", "Back (Alt+Left)", "win.back"),
            ("go-next-symbolic", "Forward (Alt+Right)", "win.forward"),
            ("go-up-symbolic", "Up (Alt+Up)", "win.up"),
        ] {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .action_name(action)
                .valign(gtk::Align::Center)
                .build();
            b.add_css_class("nav");
            hb.pack_start(&b);
        }

        let more = gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Menu").build();
        more.set_menu_model(Some(&main_menu()));
        hb.pack_end(&more);

        let persona = gtk::MenuButton::builder().tooltip_text("Personalize").build();
        {
            // A tiny 2x2 tile glyph in the accent colour: theme-independent.
            let g = gtk::Grid::builder().row_spacing(2).column_spacing(2)
                .halign(gtk::Align::Center).valign(gtk::Align::Center).build();
            for (i, alt) in [false, true, true, false].into_iter().enumerate() {
                let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                d.add_css_class("persona-dot");
                if alt {
                    d.add_css_class("alt");
                }
                g.attach(&d, (i % 2) as i32, (i / 2) as i32, 1, 1);
            }
            persona.set_child(Some(&g));
        }
        hb.pack_end(&persona);

        let btn_list = gtk::ToggleButton::builder().icon_name("view-list-symbolic").tooltip_text("Details (Ctrl+2)").build();
        let btn_tiles = gtk::ToggleButton::builder().icon_name("view-grid-symbolic").tooltip_text("Tiles (Ctrl+1)").build();
        btn_list.set_group(Some(&btn_tiles));
        hb.pack_end(&btn_list);
        hb.pack_end(&btn_tiles);
        let btn_search = gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text("Search (Ctrl+F)").build();
        hb.pack_end(&btn_search);

        // ---------------- body
        let body = gtk::Box::builder().vexpand(true).build();
        root.append(&body);
        window.set_child(Some(&root));

        let pane_scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).width_request(220).hexpand(false).build();
        pane_scroll.add_css_class("pane");
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane_scroll.set_child(Some(&pane));
        body.append(&pane_scroll);

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        body.append(&main);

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

        // ---------------- tile grid
        let tf = gtk::SignalListItemFactory::new();
        {
            let weak = weak.clone();
            tf.connect_setup(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                tile_setup(li, &weak);
            });
        }
        {
            let weak = weak.clone();
            tf.connect_bind(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let s = up!(weak);
                s.tile_bind(li);
            });
        }
        tf.connect_unbind(|_, obj| {
            let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
            if let Some(c) = li.child() {
                unsafe { c.set_data("slate-uri", String::new()) };
            }
        });
        let grid = gtk::GridView::builder()
            .model(&selection)
            .factory(&tf)
            .max_columns(40)
            .enable_rubberband(true)
            .build();
        grid.add_css_class("tiles");
        let grid_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&grid)
            .build();

        // ---------------- details list
        let details = gtk::ColumnView::builder().model(&selection).enable_rubberband(true).build();
        details.add_css_class("details");
        {
            let nf = gtk::SignalListItemFactory::new();
            let weak2 = weak.clone();
            nf.connect_setup(move |_, obj| name_setup(obj.downcast_ref().unwrap(), &weak2));
            nf.connect_bind(|_, obj| name_bind(obj.downcast_ref().unwrap()));
            let col = gtk::ColumnViewColumn::builder().title("NAME").factory(&nf).expand(true).resizable(true).build();
            details.append_column(&col);
        }
        type TextFn = fn(&FileItem) -> String;
        let text_cols: [(&str, TextFn, bool, i32); 3] = [
            ("DATE MODIFIED", |i| fileops::human_time(i.mtime), false, 170),
            ("TYPE", |i| i.type_desc.clone(), false, 180),
            ("SIZE", |i| if i.is_dir { String::new() } else { fileops::human_size(i.size) }, true, 100),
        ];
        for (title, f, right, width) in text_cols {
            let fac = gtk::SignalListItemFactory::new();
            fac.connect_setup(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let l = gtk::Label::builder()
                    .xalign(if right { 1.0 } else { 0.0 })
                    .ellipsize(pango::EllipsizeMode::End)
                    .build();
                l.add_css_class("dim");
                set_list_item(&l, li);
                li.set_child(Some(&l));
            });
            fac.connect_bind(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                if let (Some(l), Some(it)) = (
                    li.child().and_downcast::<gtk::Label>(),
                    li.item().as_ref().and_then(item_of),
                ) {
                    l.set_text(&f(&it));
                }
            });
            let col = gtk::ColumnViewColumn::builder()
                .title(title)
                .factory(&fac)
                .resizable(true)
                .fixed_width(width)
                .build();
            details.append_column(&col);
        }
        let list_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .margin_start(18)
            .margin_end(18)
            .child(&details)
            .build();

        let empty = gtk::Label::new(Some("This folder is empty"));
        empty.add_css_class("empty-label");

        let view_stack = gtk::Stack::builder()
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        view_stack.add_named(&grid_scroll, Some("tiles"));
        view_stack.add_named(&list_scroll, Some("list"));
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
            view_stack,
            empty,
            ctx_popover,
            banner_revealer,
            banner,
            status,
            free,
            pane,
            swatches: RefCell::new(vec![]),
            volume_monitor: gio::VolumeMonitor::get(),
            banner_gen: Rc::new(Cell::new(0)),
            st: RefCell::new(State::default()),
        };
        persona.set_popover(Some(&win.personalize_popover(&weak)));
        win
    }

    fn weak(self: &Rc<Self>) -> Weak<Self> {
        Rc::downgrade(self)
    }

    fn cur(&self) -> gio::File {
        self.st.borrow().cur.clone().expect("current folder")
    }

    fn in_trash(&self) -> bool {
        self.cur().uri_scheme().as_deref() == Some("trash")
    }

    // ------------------------------------------------------------ signals
    fn connect_signals(self: &Rc<Self>) {
        let w = self.weak();
        self.btn_tiles.connect_toggled(glib::clone!(#[strong] w, move |b| {
            if b.is_active() { up!(w).apply_view("tiles") }
        }));
        self.btn_list.connect_toggled(glib::clone!(#[strong] w, move |b| {
            if b.is_active() { up!(w).apply_view("list") }
        }));
        self.btn_search.connect_toggled(glib::clone!(#[strong] w, move |b| {
            let s = up!(w);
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
            let s = up!(w);
            if !e.text().is_empty() && !s.btn_search.is_active() {
                s.btn_search.set_active(true);
            }
            s.refilter();
        }));
        self.search.connect_stop_search(glib::clone!(#[strong] w, move |_| up!(w).btn_search.set_active(false)));
        self.search.connect_activate(glib::clone!(#[strong] w, move |_| {
            let s = up!(w);
            if s.selection.n_items() > 0 {
                s.selection.select_item(0, true);
                s.focus_view();
            }
        }));
        self.loc_entry.connect_activate(glib::clone!(#[strong] w, move |e| up!(w).on_location(&e.text())));
        let lk = gtk::EventControllerKey::new();
        lk.connect_key_pressed(glib::clone!(#[strong] w, move |_, key, _, _| {
            let s = up!(w, glib::Propagation::Proceed);
            if key == gdk::Key::Escape {
                s.crumb_stack.set_visible_child_name("crumbs");
                s.focus_view();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        self.loc_entry.add_controller(lk);

        self.selection.connect_selection_changed(glib::clone!(#[strong] w, move |_, _, _| up!(w).update_status()));
        self.selection.connect_items_changed(glib::clone!(#[strong] w, move |_, _, _, _| up!(w).update_status()));
        self.grid.connect_activate(glib::clone!(#[strong] w, move |_, pos| up!(w).activate_pos(pos)));
        self.details.connect_activate(glib::clone!(#[strong] w, move |_, pos| up!(w).activate_pos(pos)));

        let rclick = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        rclick.connect_pressed(glib::clone!(#[strong] w, move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            up!(w).on_right_click(x, y);
        }));
        self.view_stack.add_controller(rclick);

        let lclick = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        lclick.connect_pressed(glib::clone!(#[strong] w, move |_, n, x, y| {
            let s = up!(w);
            if n == 1 && s.list_item_at(x, y).is_none() {
                if let Some(p) = s.view_stack.pick(x, y, gtk::PickFlags::DEFAULT) {
                    if p.is::<gtk::GridView>() || p.is::<gtk::ListView>() || p.is::<gtk::ColumnView>() {
                        s.selection.unselect_all();
                    }
                }
            }
        }));
        self.view_stack.add_controller(lclick);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[strong] w, move |_, key, _, state| {
            let s = up!(w, glib::Propagation::Proceed);
            s.on_view_key(key, state)
        }));
        self.view_stack.add_controller(keys);

        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        drop.connect_drop(glib::clone!(#[strong] w, move |_, value, x, y| {
            let s = up!(w);
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            let mut dest = s.cur();
            if let Some(it) = s.list_item_at(x, y).and_then(|li| li.item()).as_ref().and_then(item_of) {
                if it.is_dir {
                    dest = it.location();
                }
            }
            s.drop_files(list.files(), dest)
        }));
        self.view_stack.add_controller(drop);

        let mouse_nav = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        mouse_nav.connect_pressed(glib::clone!(#[strong] w, move |g, _, _, _| {
            let s = up!(w);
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
            let s = up!(w, glib::Propagation::Proceed);
            let sh = shared();
            if !win.is_maximized() {
                let (ww, hh) = win.default_size();
                if ww > 0 && hh > 0 {
                    sh.settings.borrow_mut().window = (ww, hh);
                }
            }
            sh.settings.borrow().save();
            if let Some(m) = s.st.borrow_mut().monitor.take() {
                m.cancel();
            }
            s.ctx_popover.unparent();
            sh.windows.borrow_mut().retain(|x| !Rc::ptr_eq(x, &s));
            glib::Propagation::Proceed
        }));
    }

    // ------------------------------------------------------------ personalize
    fn personalize_popover(&self, weak: &Weak<Win>) -> gtk::Popover {
        let pop = gtk::Popover::new();
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
        bx.add_css_class("settings-box");
        let t = gtk::Label::builder().label("Personalize").xalign(0.0).build();
        t.add_css_class("settings-title");
        bx.append(&t);
        bx.append(&gtk::Label::builder().label("Accent colour").xalign(0.0).build());
        let grid = gtk::Grid::builder().column_spacing(4).row_spacing(4).build();
        let all: Vec<(&str, &str)> = std::iter::once(("Theme", "theme")).chain(ACCENTS.iter().copied()).collect();
        for (i, (name, color)) in all.iter().enumerate() {
            let b = gtk::Button::builder().tooltip_text(*name).build();
            b.add_css_class("swatch");
            b.add_css_class(&format!("swatch-{}", name.to_lowercase().replace(' ', "-")));
            if *name == "Theme" {
                b.set_tooltip_text(Some("Use the XFCE theme's selection colour"));
            }
            let color = color.to_string();
            self.swatches.borrow_mut().push((b.clone(), color.clone()));
            b.connect_clicked(move |_| {
                set_theme(Some(&color), None);
                for w in shared().windows.borrow().iter() {
                    w.mark_swatches();
                }
            });
            grid.attach(&b, (i % 6) as i32, (i / 6) as i32, 1, 1);
        }
        bx.append(&grid);

        bx.append(&gtk::Label::builder().label("Mode").xalign(0.0).margin_top(6).build());
        let row = gtk::Box::builder().homogeneous(true).build();
        let cur_mode = shared().settings.borrow().mode.clone();
        let mut first: Option<gtk::ToggleButton> = None;
        for &(label, mode) in crate::style::MODES {
            let t = gtk::ToggleButton::with_label(label);
            if let Some(f) = &first {
                t.set_group(Some(f));
            } else {
                first = Some(t.clone());
            }
            t.set_active(cur_mode == mode);
            t.connect_toggled(move |b| if b.is_active() { set_theme(None, Some(mode)) });
            row.append(&t);
        }
        bx.append(&row);

        let tb = gtk::CheckButton::builder()
            .label("Use XFCE window title bar (new windows)")
            .active(shared().settings.borrow().system_titlebar)
            .margin_top(6)
            .build();
        tb.connect_toggled(|c| {
            let sh = shared();
            sh.settings.borrow_mut().system_titlebar = c.is_active();
            sh.settings.borrow().save();
        });
        bx.append(&tb);

        let def = gtk::Button::builder().label("Make Rusty my default file manager").margin_top(10).build();
        def.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            let s = up!(weak);
            let problems = integration::make_default();
            if problems.is_empty() {
                s.show_banner("Rusty is now your default file manager", false);
            } else {
                s.show_banner(&format!("Couldn't fully set default: {}", problems.join("; ")), true);
            }
        }));
        bx.append(&def);
        pop.set_child(Some(&bx));
        pop.connect_show(glib::clone!(#[strong] weak, move |_| up!(weak).mark_swatches()));
        pop
    }

    fn mark_swatches(&self) {
        let accent = shared().settings.borrow().accent.to_lowercase();
        for (b, c) in self.swatches.borrow().iter() {
            if c.to_lowercase() == accent {
                b.add_css_class("chosen");
            } else {
                b.remove_css_class("chosen");
            }
        }
    }

    // ------------------------------------------------------------ pane
    fn build_pane(self: &Rc<Self>) {
        clear_box(&self.pane);
        let mut buttons = vec![];
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("pane-header");
        header.append(&gtk::Image::builder().icon_name("rusty").pixel_size(32).build());
        let title = gtk::Label::builder().label("Rusty").xalign(0.0).build();
        title.add_css_class("pane-title");
        header.append(&title);
        self.pane.append(&header);

        // Each location appears once, even if it is also a GTK/Thunar bookmark
        // or a mount: compare by canonical path (or URI for non-local places).
        let seen: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
        let key = |f: &gio::File| -> String {
            match f.path() {
                Some(p) => std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned(),
                None => f.uri().trim_end_matches('/').to_string(),
            }
        };
        let first_time = |f: &gio::File| seen.borrow_mut().insert(key(f));

        let section = |label: &str| {
            let l = gtk::Label::builder().label(label).xalign(0.0).build();
            l.add_css_class("pane-section");
            self.pane.append(&l);
        };
        let w = self.weak();
        let mut entry = |label: &str,
                         icon: Option<gio::Icon>,
                         icon_name: &str,
                         file: Option<gio::File>,
                         on_click: Option<Box<dyn Fn()>>,
                         eject: Option<Box<dyn Fn()>>,
                         unpin: bool| {
            let b = gtk::Button::new();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let img = match &icon {
                Some(i) => gtk::Image::from_gicon(i),
                None => gtk::Image::from_icon_name(icon_name),
            };
            img.set_pixel_size(16);
            img.set_hexpand(true);
            img.set_halign(gtk::Align::Center);
            // Small accent square with a white glyph, like a mini tile.
            let sq = gtk::Box::builder().width_request(28).height_request(28).valign(gtk::Align::Center).hexpand(false).build();
            sq.add_css_class("pane-icon");
            sq.append(&img);
            row.append(&sq);
            row.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
            if let Some(ej) = eject {
                let e = gtk::Button::builder().icon_name("media-eject-symbolic").tooltip_text("Eject").build();
                e.connect_clicked(move |_| ej());
                row.append(&e);
            }
            b.set_child(Some(&row));
            if let Some(f) = on_click {
                b.connect_clicked(move |_| f());
            } else if let Some(f) = file.clone() {
                b.connect_clicked(glib::clone!(#[strong] w, #[strong] f, move |_| up!(w).navigate(f.clone(), true)));
                let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
                drop.connect_drop(glib::clone!(#[strong] w, #[strong] f, move |_, v, _, _| {
                    let s = up!(w);
                    match v.get::<gdk::FileList>() {
                        Ok(list) => s.drop_files(list.files(), f.clone()),
                        Err(_) => false,
                    }
                }));
                b.add_controller(drop);
                if unpin {
                    let g = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
                    g.connect_pressed(glib::clone!(#[strong] w, #[strong] f, #[weak] b, move |_, _, x, y| {
                        let s = up!(w);
                        s.pane_unpin_menu(&b, &f, x, y);
                    }));
                    b.add_controller(g);
                }
            }
            self.pane.append(&b);
            buttons.push((b, file));
        };

        section("PLACES");
        let home = glib::home_dir();
        first_time(&gio::File::for_path(&home));
        entry("Home", None, "user-home-symbolic", Some(gio::File::for_path(&home)), None, None, false);
        for (dir, icon) in [
            (glib::UserDirectory::Desktop, "user-desktop-symbolic"),
            (glib::UserDirectory::Documents, "folder-documents-symbolic"),
            (glib::UserDirectory::Downloads, "folder-download-symbolic"),
            (glib::UserDirectory::Pictures, "folder-pictures-symbolic"),
            (glib::UserDirectory::Music, "folder-music-symbolic"),
            (glib::UserDirectory::Videos, "folder-videos-symbolic"),
        ] {
            if let Some(p) = glib::user_special_dir(dir) {
                if p.is_dir() && first_time(&gio::File::for_path(&p)) {
                    let label = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    entry(&label, None, icon, Some(gio::File::for_path(&p)), None, None, false);
                }
            }
        }
        let trash = gio::File::for_uri("trash:///");
        first_time(&trash);
        entry("Trash", None, "user-trash-symbolic", Some(trash), None, None, false);

        // Bookmarks that aren't already shown above, and still exist (local ones).
        let pins: Vec<(gio::File, String)> = integration::read_bookmarks()
            .into_iter()
            .filter(|(f, _)| f.path().is_none_or(|p| p.is_dir()))
            .filter(|(f, _)| first_time(f))
            .collect();
        if !pins.is_empty() {
            section("PINNED");
            for (f, label) in pins {
                let icon = if f.path().is_some() { "folder-symbolic" } else { "folder-remote-symbolic" };
                entry(&label, None, icon, Some(f), None, None, true);
            }
        }

        section("DEVICES");
        let root_fs = gio::File::for_path("/");
        first_time(&root_fs);
        entry("File System", None, "drive-harddisk-symbolic", Some(root_fs), None, None, false);
        for mount in self.volume_monitor.mounts() {
            if mount.is_shadowed() {
                continue;
            }
            let root = mount.root();
            if !first_time(&root) {
                continue;
            }
            let ej: Option<Box<dyn Fn()>> = if mount.can_eject() || mount.can_unmount() {
                let m = mount.clone();
                let w = w.clone();
                Some(Box::new(move || {
                    let s = up!(w);
                    let op = gtk::MountOperation::new(Some(&s.window));
                    let w2 = w.clone();
                    let done = move |r: Result<(), glib::Error>| {
                        let s = up!(w2);
                        match r {
                            Ok(()) => s.show_banner("Safe to remove", false),
                            Err(e) => s.show_banner(e.message(), true),
                        }
                        if !s.cur().query_exists(gio::Cancellable::NONE) {
                            s.navigate(gio::File::for_path(glib::home_dir()), true);
                        }
                    };
                    if m.can_eject() {
                        m.eject_with_operation(gio::MountUnmountFlags::NONE, Some(&op), gio::Cancellable::NONE, done);
                    } else {
                        m.unmount_with_operation(gio::MountUnmountFlags::NONE, Some(&op), gio::Cancellable::NONE, done);
                    }
                }))
            } else {
                None
            };
            entry(&mount.name(), Some(mount.symbolic_icon()), "", Some(root), None, ej, false);
        }
        for vol in self.volume_monitor.volumes() {
            if vol.get_mount().is_none() && vol.can_mount() {
                let v = vol.clone();
                let w = w.clone();
                let click: Box<dyn Fn()> = Box::new(move || {
                    let s = up!(w);
                    let op = gtk::MountOperation::new(Some(&s.window));
                    let w2 = w.clone();
                    let v2 = v.clone();
                    v.mount(gio::MountMountFlags::NONE, Some(&op), gio::Cancellable::NONE, move |r| {
                        let s = up!(w2);
                        match r {
                            Ok(()) => {
                                if let Some(m) = v2.get_mount() {
                                    s.navigate(m.root(), true);
                                }
                            }
                            Err(e) => s.show_banner(&format!("Couldn't mount {}: {}", v2.name(), e.message()), true),
                        }
                    });
                });
                entry(&vol.name(), Some(vol.symbolic_icon()), "", None, Some(click), None, false);
            }
        }
        self.st.borrow_mut().pane_buttons = buttons;
        self.mark_pane();
    }

    fn pane_unpin_menu(self: &Rc<Self>, b: &gtk::Button, f: &gio::File, x: f64, y: f64) {
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        let unpin = gtk::Button::with_label("Remove from pane");
        unpin.add_css_class("flat");
        let w = self.weak();
        unpin.connect_clicked(glib::clone!(#[strong] f, #[weak] pop, move |_| {
            pop.popdown();
            integration::remove_bookmark(&f);
            let s = up!(w);
            glib::idle_add_local_once(move || s.build_pane());
        }));
        pop.set_child(Some(&unpin));
        pop.set_parent(b);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }

    fn mark_pane(&self) {
        let st = self.st.borrow();
        let Some(cur) = &st.cur else { return };
        for (b, f) in &st.pane_buttons {
            if f.as_ref().is_some_and(|f| f.equal(cur)) {
                b.add_css_class("active");
            } else {
                b.remove_css_class("active");
            }
        }
    }

    // ------------------------------------------------------------ tiles
    fn tile_bind(self: &Rc<Self>, li: &gtk::ListItem) {
        let Some(ov) = li.child() else { return };
        let Some(it) = li.item().as_ref().and_then(item_of) else { return };
        let Some(p) = tile_parts(&ov) else { return };
        unsafe { ov.set_data("slate-uri", it.uri.clone()) };
        set_kind_class(&ov, it.kind);
        if it.hidden {
            ov.add_css_class("hidden-file");
        } else {
            ov.remove_css_class("hidden-file");
        }
        p.name.set_text(&it.display);
        let size = if it.is_dir { String::new() } else { fileops::human_size(it.size) };
        let tip = if it.is_dir { format!("{}\n{}", it.display, it.type_desc) } else { format!("{}\n{} · {}", it.display, it.type_desc, size) };
        ov.set_tooltip_text(Some(&tip));
        p.meta.set_text(&size);
        match it.gicon() {
            Some(i) => p.icon.set_from_gicon(&i),
            None => p.icon.set_icon_name(Some("text-x-generic-symbolic")),
        }
        let cached = self.st.borrow().thumbs.get(&it.uri).cloned();
        match cached {
            Some(tex) => show_thumb(p, tex.as_ref()),
            None => {
                show_thumb(p, None);
                self.request_thumb(&ov, &it);
            }
        }
    }

    fn request_thumb(self: &Rc<Self>, ov: &gtk::Widget, it: &FileItem) {
        let path: Option<PathBuf> = it.thumb_path.clone().or_else(|| {
            (it.kind == "image" && it.size < 30_000_000).then(|| it.local_path.clone()).flatten()
        });
        let Some(path) = path else { return };
        let uri = it.uri.clone();
        let generation = self.st.borrow().generation;
        self.st.borrow_mut().thumbs.insert(uri.clone(), None); // in flight
        let w = self.weak();
        let ov = ov.downgrade();
        glib::spawn_future_local(async move {
            // Pixbufs aren't Send, so hand raw pixels back to the main thread.
            let raw = gio::spawn_blocking(move || {
                let p = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, TILE * 2, TILE * 2, true).ok()?;
                let p = p.apply_embedded_orientation().unwrap_or(p);
                Some((p.width(), p.height(), p.rowstride() as usize, p.has_alpha(), p.read_pixel_bytes()))
            })
            .await
            .ok()
            .flatten();
            let s = up!(w);
            if s.st.borrow().generation != generation {
                return;
            }
            let tex = raw.map(|(w, h, stride, alpha, bytes)| {
                let fmt = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                gdk::MemoryTexture::new(w, h, fmt, &bytes, stride).upcast::<gdk::Texture>()
            });
            {
                let mut st = s.st.borrow_mut();
                if st.thumbs.len() > 800 {
                    st.thumbs.clear();
                }
                st.thumbs.insert(uri.clone(), tex.clone());
            }
            if let Some(ov) = ov.upgrade() {
                if bound_uri(&ov).as_deref() == Some(uri.as_str()) {
                    if let Some(p) = tile_parts(&ov) {
                        show_thumb(p, tex.as_ref());
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------ navigation
    pub fn navigate(self: &Rc<Self>, folder: gio::File, record: bool) {
        {
            let mut st = self.st.borrow_mut();
            if record {
                if let Some(cur) = st.cur.clone() {
                    if !folder.equal(&cur) {
                        st.back.push(cur);
                        st.fwd.clear();
                    }
                }
            }
            st.cur = Some(folder.clone());
            st.thumbs.clear();
        }
        self.search.set_text("");
        self.btn_search.set_active(false);
        self.crumb_stack.set_visible_child_name("crumbs");
        self.load(false);
        self.update_crumbs();
        self.update_nav_actions();
        if self.st.borrow().pane_buttons.is_empty() {
            self.build_pane();
        }
        self.mark_pane();
        self.watch(&folder);
    }

    fn update_nav_actions(&self) {
        let st = self.st.borrow();
        let cur = st.cur.as_ref().unwrap();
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

    fn go_back(self: &Rc<Self>) {
        let prev = {
            let mut st = self.st.borrow_mut();
            let p = st.back.pop();
            if p.is_some() {
                let cur = st.cur.clone().unwrap();
                st.fwd.push(cur);
            }
            p
        };
        if let Some(p) = prev {
            self.navigate(p, false);
        }
    }

    fn go_forward(self: &Rc<Self>) {
        let next = {
            let mut st = self.st.borrow_mut();
            let n = st.fwd.pop();
            if n.is_some() {
                let cur = st.cur.clone().unwrap();
                st.back.push(cur);
            }
            n
        };
        if let Some(n) = next {
            self.navigate(n, false);
        }
    }

    fn go_up(self: &Rc<Self>) {
        let cur = self.cur();
        if let Some(parent) = cur.parent() {
            let name = cur.basename().map(|b| b.to_string_lossy().into_owned());
            self.navigate(parent, true);
            self.st.borrow_mut().pending_select = name.map(|n| HashSet::from([n]));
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
            .unwrap_or_else(|_| f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string()))
    }

    fn update_crumbs(self: &Rc<Self>) {
        let cur = self.cur();
        let label = Self::folder_label(&cur);
        self.heading.set_text(&label);
        self.window.set_title(Some(&format!("{label} – Rusty")));
        clear_box(&self.crumbs);
        let home = gio::File::for_path(glib::home_dir());
        let mut chain = vec![];
        let mut f = Some(cur.clone());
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
                f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
            };
            let b = gtk::Button::with_label(&text);
            if i == n - 1 {
                b.add_css_class("current");
            }
            b.connect_clicked(glib::clone!(#[strong] w, move |_| up!(w).navigate(f.clone(), true)));
            self.crumbs.append(&b);
        }
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Type a location (Ctrl+L)")
            .action_name("win.location")
            .build();
        self.crumbs.append(&edit);
    }

    fn watch(self: &Rc<Self>, folder: &gio::File) {
        if let Some(m) = self.st.borrow_mut().monitor.take() {
            m.cancel();
        }
        if let Ok(m) = folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            let w = self.weak();
            m.connect_changed(move |_, _, _, _| {
                let s = up!(w);
                let mut st = s.st.borrow_mut();
                if let Some(id) = st.reload_src.take() {
                    id.remove();
                }
                let w2 = w.clone();
                st.reload_src = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                    let s = up!(w2);
                    s.st.borrow_mut().reload_src = None;
                    s.load(true);
                }));
            });
            self.st.borrow_mut().monitor = Some(m);
        }
    }

    // ------------------------------------------------------------ loading
    fn load(self: &Rc<Self>, keep_selection: bool) {
        let keep: Option<HashSet<String>> = keep_selection.then(|| self.selected_items().into_iter().map(|i| i.name).collect());
        let (generation, folder) = {
            let mut st = self.st.borrow_mut();
            st.generation += 1;
            if st.pending_select.is_none() {
                st.pending_select = keep;
            }
            (st.generation, st.cur.clone().unwrap())
        };
        self.free.set_text("");
        let uri = folder.uri().to_string();
        let w = self.weak();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || fileops::list_dir(&uri)).await;
            let s = up!(w);
            if s.st.borrow().generation != generation {
                return;
            }
            let Ok((items, err, free)) = res else { return };
            s.load_done(folder, items, err, free);
        });
    }

    fn load_done(self: &Rc<Self>, folder: gio::File, mut items: Vec<FileItem>, err: Option<glib::Error>, free: Option<u64>) {
        if let Some(e) = &err {
            if e.matches(gio::IOErrorEnum::NotMounted) {
                let op = gtk::MountOperation::new(Some(&self.window));
                let w = self.weak();
                folder.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), gio::Cancellable::NONE, move |r| {
                    let s = up!(w);
                    match r {
                        Ok(()) => {
                            s.load(false);
                            s.build_pane();
                        }
                        Err(e) => s.show_banner(&format!("Couldn't connect: {}", e.message()), true),
                    }
                });
                return;
            }
            let hint = if folder.uri_scheme().as_deref() != Some("file") && e.matches(gio::IOErrorEnum::NotSupported) {
                " (install the gvfs package for Trash and network locations)"
            } else {
                ""
            };
            self.show_banner(&format!("Can't open “{}”: {}{hint}", Self::folder_label(&folder), e.message()), true);
        }
        self.sort(&mut items);
        let objs: Vec<glib::BoxedAnyObject> = items.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objs);
        self.free.set_text(&free.map(|f| format!("{} free", fileops::human_size(f))).unwrap_or_default());
        let want = self.st.borrow_mut().pending_select.take();
        if let Some(want) = want {
            let mut first = None;
            for i in 0..self.selection.n_items() {
                if let Some(it) = self.selection.item(i).as_ref().and_then(item_of) {
                    if want.contains(&it.name) {
                        self.selection.select_item(i, false);
                        first.get_or_insert(i);
                    }
                }
            }
            if first.is_some() && self.window.is_active() {
                self.focus_view();
            }
        }
        self.update_empty();
    }

    fn sort(&self, items: &mut Vec<FileItem>) {
        let (mode, rev) = {
            let s = shared();
            let s = s.settings.borrow();
            (s.sort.clone(), s.sort_reverse)
        };
        let sort_part = |v: &mut Vec<FileItem>| {
            match mode.as_str() {
                "modified" => v.sort_by_cached_key(|i| (i.mtime, fileops::natural_key(&i.display))),
                "size" => v.sort_by_cached_key(|i| (i.size, fileops::natural_key(&i.display))),
                "type" => v.sort_by_cached_key(|i| (i.type_desc.to_lowercase(), fileops::natural_key(&i.display))),
                _ => v.sort_by_cached_key(|i| fileops::natural_key(&i.display)),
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

    fn resort(self: &Rc<Self>) {
        let keep: HashSet<String> = self.selected_items().into_iter().map(|i| i.name).collect();
        let mut items: Vec<FileItem> = (0..self.store.n_items())
            .filter_map(|i| self.store.item(i).as_ref().and_then(item_of))
            .collect();
        self.sort(&mut items);
        let objs: Vec<glib::BoxedAnyObject> = items.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objs);
        for i in 0..self.selection.n_items() {
            if let Some(it) = self.selection.item(i).as_ref().and_then(item_of) {
                if keep.contains(&it.name) {
                    self.selection.select_item(i, false);
                }
            }
        }
    }

    // ------------------------------------------------------------ view helpers
    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
        self.update_empty();
    }

    fn update_empty(&self) {
        if self.selection.n_items() == 0 {
            self.empty.set_text(if self.search.text().is_empty() { "This folder is empty" } else { "No matches" });
            self.view_stack.set_visible_child_name("empty");
        } else {
            let v = shared().settings.borrow().view.clone();
            self.view_stack.set_visible_child_name(&v);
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

    fn apply_view(&self, view: &str) {
        shared().settings.borrow_mut().view = view.to_string();
        let btn = if view == "tiles" { &self.btn_tiles } else { &self.btn_list };
        if !btn.is_active() {
            btn.set_active(true);
        }
        if self.view_stack.visible_child_name().as_deref() != Some("empty") {
            self.view_stack.set_visible_child_name(view);
        }
        self.focus_view();
    }

    fn focus_view(&self) {
        if shared().settings.borrow().view == "tiles" {
            self.grid.grab_focus();
        } else {
            self.details.grab_focus();
        }
    }

    fn selected_items(&self) -> Vec<FileItem> {
        let bs = self.selection.selection();
        (0..bs.size())
            .filter_map(|i| self.selection.item(bs.nth(i as u32)).as_ref().and_then(item_of))
            .collect()
    }

    fn list_item_at(&self, x: f64, y: f64) -> Option<gtk::ListItem> {
        let mut w = self.view_stack.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(cur) = w {
            if cur == *self.view_stack.upcast_ref::<gtk::Widget>() {
                break;
            }
            if let Some(li) = list_item_of(&cur) {
                return Some(li);
            }
            w = cur.parent();
        }
        None
    }

    // ------------------------------------------------------------ input
    fn activate_pos(self: &Rc<Self>, pos: u32) {
        if let Some(it) = self.selection.item(pos).as_ref().and_then(item_of) {
            self.open_item(&it, None);
        }
    }

    fn open_item(self: &Rc<Self>, it: &FileItem, app: Option<gio::AppInfo>) {
        if it.is_dir && app.is_none() {
            self.navigate(it.location(), true);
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

    fn on_view_key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let mods = state & (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::ALT_MASK);
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let shift = gdk::ModifierType::SHIFT_MASK;
        let none = gdk::ModifierType::empty();
        let k = key.to_lower();
        let action = if mods == ctrl && k == gdk::Key::c {
            "copy"
        } else if mods == ctrl && k == gdk::Key::x {
            "cut"
        } else if mods == ctrl && k == gdk::Key::v {
            "paste"
        } else if mods == none && (key == gdk::Key::Delete || key == gdk::Key::KP_Delete) {
            "trash"
        } else if mods == shift && (key == gdk::Key::Delete || key == gdk::Key::KP_Delete) {
            "delete"
        } else if mods == none && key == gdk::Key::BackSpace {
            "up"
        } else {
            return glib::Propagation::Proceed;
        };
        let _ = WidgetExt::activate_action(&self.window, &format!("win.{action}"), None);
        glib::Propagation::Stop
    }

    fn on_location(self: &Rc<Self>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let expanded = if let Some(rest) = text.strip_prefix('~') {
            format!("{}{}", glib::home_dir().display(), rest)
        } else {
            text.to_string()
        };
        let f = gio::File::for_parse_name(&expanded);
        let ty = f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
        if ty == gio::FileType::Regular {
            if let Some(parent) = f.parent() {
                let name = f.basename().map(|b| b.to_string_lossy().into_owned());
                self.navigate(parent, true);
                self.st.borrow_mut().pending_select = name.map(|n| HashSet::from([n]));
            }
        } else {
            self.navigate(f, true);
        }
        self.focus_view();
    }

    // ------------------------------------------------------------ menus
    fn item_menu(&self) -> gio::Menu {
        let items = self.selected_items();
        let m = gio::Menu::new();
        if self.in_trash() {
            let s = gio::Menu::new();
            s.append(Some("Restore"), Some("win.restore"));
            s.append(Some("Delete Permanently…"), Some("win.delete"));
            m.append_section(None, &s);
            return m;
        }
        let single_dir = items.len() == 1 && items[0].is_dir;
        let s1 = gio::Menu::new();
        s1.append(Some("Open"), Some("win.open"));
        if items.len() == 1 {
            let it = &items[0];
            if it.is_dir {
                s1.append(Some("Open in New Window"), Some("win.open-new-window"));
            }
            let ctype = if it.is_dir { "inode/directory".to_string() } else { it.ctype.clone() };
            let apps = gio::Menu::new();
            let mut seen = HashSet::new();
            for app in gio::AppInfo::recommended_for_type(&ctype).into_iter().chain(gio::AppInfo::all_for_type(&ctype)) {
                let Some(id) = app.id() else { continue };
                if id == integration::DESKTOP_ID || !seen.insert(id.to_string()) {
                    continue;
                }
                let mi = gio::MenuItem::new(Some(&app.display_name()), None);
                mi.set_action_and_target_value(Some("win.open-with"), Some(&id.to_variant()));
                apps.append_item(&mi);
                if seen.len() >= 12 {
                    break;
                }
            }
            if !seen.is_empty() {
                s1.append_submenu(Some("Open With"), &apps);
            }
        }
        m.append_section(None, &s1);
        let s2 = gio::Menu::new();
        s2.append(Some("Cut"), Some("win.cut"));
        s2.append(Some("Copy"), Some("win.copy"));
        if single_dir {
            s2.append(Some("Paste Into Folder"), Some("win.paste-into"));
        }
        s2.append(Some("Copy Path"), Some("win.copy-path"));
        if items.len() == 1 {
            s2.append(Some("Rename…"), Some("win.rename"));
        }
        m.append_section(None, &s2);
        if single_dir {
            let s3 = gio::Menu::new();
            s3.append(Some("Pin to Pane"), Some("win.bookmark-selected"));
            s3.append(Some("Open Terminal Here"), Some("win.open-terminal-selected"));
            m.append_section(None, &s3);
        }
        let all_local = !items.is_empty() && items.iter().all(|i| i.local_path.is_some());
        if all_local {
            let sa = gio::Menu::new();
            let fmts = gio::Menu::new();
            fmts.append(Some("Zip archive (.zip)"), Some("win.compress::zip"));
            fmts.append(Some("Tarball (.tar.gz)"), Some("win.compress::tar.gz"));
            sa.append_submenu(Some("Compress"), &fmts);
            if items.iter().all(|i| !i.is_dir && crate::archive::can_extract(&i.name)) {
                sa.append(Some("Extract Here"), Some("win.extract"));
            }
            m.append_section(None, &sa);
        }
        let s4 = gio::Menu::new();
        s4.append(Some("Move to Trash"), Some("win.trash"));
        s4.append(Some("Delete Permanently…"), Some("win.delete"));
        m.append_section(None, &s4);
        m
    }

    fn background_menu(&self) -> gio::Menu {
        let m = gio::Menu::new();
        if self.in_trash() {
            let s = gio::Menu::new();
            s.append(Some("Empty Trash…"), Some("win.empty-trash"));
            m.append_section(None, &s);
            return m;
        }
        let s1 = gio::Menu::new();
        s1.append(Some("New Folder…"), Some("win.new-folder"));
        s1.append(Some("Paste"), Some("win.paste"));
        s1.append(Some("Open Terminal Here"), Some("win.open-terminal"));
        m.append_section(None, &s1);
        m.append_section(None, &sort_menu());
        let s3 = gio::Menu::new();
        s3.append(Some("Select All"), Some("win.select-all"));
        s3.append(Some("Show Hidden Files"), Some("win.show-hidden"));
        s3.append(Some("Pin Folder to Pane"), Some("win.bookmark"));
        m.append_section(None, &s3);
        m
    }

    // ------------------------------------------------------------ actions
    fn add_act(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Win>) + 'static) {
        let a = gio::SimpleAction::new(name, None);
        let w = self.weak();
        a.connect_activate(move |_, _| {
            if let Some(s) = w.upgrade() {
                f(&s);
            }
        });
        self.window.add_action(&a);
    }

    fn init_actions(self: &Rc<Self>) {
        self.add_act("back", |s| s.go_back());
        self.add_act("forward", |s| s.go_forward());
        self.add_act("up", |s| s.go_up());
        self.add_act("reload", |s| s.load(true));
        self.add_act("close", |s| s.window.close());
        self.add_act("location", |s| {
            s.loc_entry.set_text(&s.cur().parse_name());
            s.crumb_stack.set_visible_child_name("entry");
            s.loc_entry.grab_focus();
        });
        self.add_act("search", |s| s.btn_search.set_active(!s.btn_search.is_active()));
        self.add_act("new-window", |s| new_window(&s.app, Some(s.cur()), None));
        self.add_act("new-folder", |s| s.act_new_folder());
        self.add_act("open", |s| s.act_open());
        self.add_act("open-new-window", |s| {
            for it in s.selected_items().into_iter().filter(|i| i.is_dir) {
                new_window(&s.app, Some(it.location()), None);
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
                s.run_op(move || fileops::restore(pairs), msg);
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
                move |_| up!(w).run_op(fileops::empty_trash, "Trash emptied".into()),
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
        self.add_act("view-tiles", |s| s.apply_view("tiles"));
        self.add_act("view-list", |s| s.apply_view("list"));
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

        self.add_act("extract", |s| s.act_extract());
        let w = self.weak();
        let cz = gio::SimpleAction::new("compress", Some(glib::VariantTy::STRING));
        cz.connect_activate(glib::clone!(#[strong] w, move |_, p| {
            let s = up!(w);
            let Some(fmt) = p.and_then(|p| p.get::<String>()).and_then(|f| crate::archive::Format::from_id(&f)) else { return };
            s.act_compress(fmt);
        }));
        self.window.add_action(&cz);
        let ow = gio::SimpleAction::new("open-with", Some(glib::VariantTy::STRING));
        ow.connect_activate(glib::clone!(#[strong] w, move |_, p| {
            let s = up!(w);
            let Some(id) = p.and_then(|p| p.get::<String>()) else { return };
            let Some(app) = crate::integration::app_by_id(&id) else { return };
            let files: Vec<gio::File> = s.selected_items().iter().map(|i| i.location()).collect();
            let ctx = WidgetExt::display(&s.window).app_launch_context();
            if let Err(e) = app.launch(&files, Some(&ctx)) {
                s.show_banner(&format!("Couldn't launch {}: {}", app.display_name(), e.message()), true);
            }
        }));
        self.window.add_action(&ow);

        let (hidden, sort, rev) = {
            let sh = shared();
            let st = sh.settings.borrow();
            (st.show_hidden, st.sort.clone(), st.sort_reverse)
        };
        let hid = gio::SimpleAction::new_stateful("show-hidden", None, &hidden.to_variant());
        hid.connect_change_state(glib::clone!(#[strong] w, move |a, v| {
            let s = up!(w);
            let Some(v) = v else { return };
            a.set_state(v);
            shared().settings.borrow_mut().show_hidden = v.get::<bool>().unwrap_or(false);
            for win in shared().windows.borrow().iter() {
                win.refilter();
            }
            s.refilter();
        }));
        self.window.add_action(&hid);

        let srt = gio::SimpleAction::new_stateful("sort", Some(glib::VariantTy::STRING), &sort.to_variant());
        srt.connect_change_state(glib::clone!(#[strong] w, move |a, v| {
            let s = up!(w);
            let Some(v) = v else { return };
            a.set_state(v);
            shared().settings.borrow_mut().sort = v.get::<String>().unwrap_or_else(|| "name".into());
            s.resort();
        }));
        self.window.add_action(&srt);

        let rv = gio::SimpleAction::new_stateful("sort-reverse", None, &rev.to_variant());
        rv.connect_change_state(glib::clone!(#[strong] w, move |a, v| {
            let s = up!(w);
            let Some(v) = v else { return };
            a.set_state(v);
            shared().settings.borrow_mut().sort_reverse = v.get::<bool>().unwrap_or(false);
            s.resort();
        }));
        self.window.add_action(&rv);
    }

    fn open_terminal(&self, folder: &gio::File) {
        let ok = folder.path().is_some_and(|p| integration::open_terminal(&p));
        if !ok {
            self.show_banner("Couldn't open a terminal here", true);
        }
    }

    fn act_open(self: &Rc<Self>) {
        let items = self.selected_items();
        if items.len() == 1 {
            self.open_item(&items[0], None);
            return;
        }
        for it in &items {
            if it.is_dir {
                new_window(&self.app, Some(it.location()), None);
            } else {
                self.open_item(it, None);
            }
        }
    }

    fn act_new_folder(self: &Rc<Self>) {
        let cur = self.cur();
        let suggested = fileops::unique_child(&cur, "New Folder", false)
            .basename()
            .map(|b| b.to_string_lossy().into_owned())
            .unwrap_or_else(|| "New Folder".into());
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
                let s = up!(w);
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('/') {
                    s.show_banner("That isn't a valid folder name", true);
                    return;
                }
                match cur.child(&name).make_directory(gio::Cancellable::NONE) {
                    Ok(()) => s.st.borrow_mut().pending_select = Some(HashSet::from([name])),
                    Err(e) => s.show_banner(e.message(), true),
                }
            },
        );
    }

    fn act_rename(self: &Rc<Self>) {
        let items = self.selected_items();
        if items.len() != 1 || self.in_trash() {
            return;
        }
        let it = items[0].clone();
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
                let s = up!(w);
                let new = new.trim().to_string();
                if new.is_empty() || new == it.display {
                    return;
                }
                if new.contains('/') {
                    s.show_banner("Names can't contain “/”", true);
                    return;
                }
                match it.file().set_display_name(&new, gio::Cancellable::NONE) {
                    Ok(_) => s.st.borrow_mut().pending_select = Some(HashSet::from([new])),
                    Err(e) => s.show_banner(e.message(), true),
                }
            },
        );
    }

    fn act_clip(&self, cut: bool) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        *shared().clip.borrow_mut() = Some((uris.clone(), cut));
        // Same formats Thunar/Nautilus use, so copy/paste works between them.
        let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
        let urilist = uris.join("\r\n") + "\r\n";
        let plain: Vec<String> = items.iter().map(|i| i.file().parse_name().to_string()).collect();
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes("x-special/gnome-copied-files", &glib::Bytes::from_owned(gnome.into_bytes())),
            gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(urilist.into_bytes())),
            gdk::ContentProvider::for_value(&plain.join("\n").to_value()),
        ]);
        let _ = self.window.clipboard().set_content(Some(&provider));
        self.show_banner(&format!("{} {}", if cut { "Cut" } else { "Copied" }, plural(items.len(), "item")), false);
    }

    fn act_paste(self: &Rc<Self>, dest: gio::File) {
        let clip = self.window.clipboard();
        let w = self.weak();
        let internal = {
            let w = w.clone();
            let dest = dest.clone();
            move || {
                let s = up!(w);
                let c = shared().clip.borrow().clone();
                if let Some((uris, cut)) = c {
                    s.paste_uris(uris, cut, dest.clone());
                }
            }
        };
        let formats = clip.formats();
        let has = formats.contain_mime_type("x-special/gnome-copied-files") || formats.contain_mime_type("text/uri-list");
        if clip.is_local() || !has {
            internal();
            return;
        }
        glib::spawn_future_local(async move {
            let mimes = ["x-special/gnome-copied-files", "text/uri-list"];
            let Ok((stream, mime)) = clip.read_future(&mimes, glib::Priority::DEFAULT).await else {
                internal();
                return;
            };
            let out = gio::MemoryOutputStream::new_resizable();
            let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
            if out.splice_future(&stream, flags, glib::Priority::DEFAULT).await.is_err() {
                internal();
                return;
            }
            let bytes = out.steal_as_bytes();
            let text = String::from_utf8_lossy(&bytes).replace('\r', "");
            let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            let mut cut = false;
            if mime == "x-special/gnome-copied-files" && !lines.is_empty() {
                cut = lines[0] == "cut";
                lines.remove(0);
            }
            let uris: Vec<String> = lines.into_iter().filter(|l| !l.starts_with('#')).map(String::from).collect();
            if !uris.is_empty() {
                up!(w).paste_uris(uris, cut, dest);
            }
        });
    }

    fn paste_uris(self: &Rc<Self>, uris: Vec<String>, cut: bool, dest: gio::File) {
        if cut {
            *shared().clip.borrow_mut() = None;
        }
        let names: HashSet<String> = uris
            .iter()
            .filter_map(|u| gio::File::for_uri(u).basename())
            .map(|b| b.to_string_lossy().into_owned())
            .collect();
        self.st.borrow_mut().pending_select = Some(names);
        let msg = format!("{} {}", if cut { "Moved" } else { "Pasted" }, plural(uris.len(), "item"));
        let d = dest.uri().to_string();
        self.run_op(move || fileops::paste(uris, d, cut), msg);
    }

    fn drop_files(self: &Rc<Self>, files: Vec<gio::File>, dest: gio::File) -> bool {
        let files: Vec<gio::File> = files.into_iter().filter(|f| !f.equal(&dest)).collect();
        if files.is_empty() {
            return false;
        }
        let fs_id = |f: &gio::File| {
            f.query_info("id::filesystem", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                .ok()
                .and_then(|i| i.attribute_string("id::filesystem"))
        };
        // Same filesystem → move (like Thunar); otherwise copy.
        let mv = matches!((fs_id(&dest), fs_id(&files[0])), (Some(a), Some(b)) if a == b);
        let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
        let msg = format!("{} {}", if mv { "Moved" } else { "Copied" }, plural(uris.len(), "item"));
        let d = dest.uri().to_string();
        self.run_op(move || fileops::paste(uris, d, mv), msg);
        true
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
        self.run_op(move || fileops::trash(uris), msg);
    }

    fn act_delete(self: &Rc<Self>) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let what = if items.len() == 1 { format!("“{}”", items[0].display) } else { format!("These {} items", items.len()) };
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
            move |_| up!(w).run_op(move || fileops::delete(uris), "Deleted".into()),
        );
    }

    fn act_compress(self: &Rc<Self>, fmt: crate::archive::Format) {
        let items = self.selected_items();
        let paths: Vec<PathBuf> = items.iter().filter_map(|i| i.local_path.clone()).collect();
        if paths.is_empty() || paths.len() != items.len() {
            return;
        }
        let cur = self.cur();
        let name = crate::archive::suggested_name(&paths, fmt);
        let dest = fileops::unique_child(&cur, &name, false);
        let Some(dest_path) = dest.path() else { return };
        let dest_name = dest_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.st.borrow_mut().pending_select = Some(HashSet::from([dest_name.clone()]));
        self.show_banner(&format!("Compressing to “{dest_name}”…"), false);
        self.run_op(
            move || match crate::archive::compress(&paths, &dest_path, fmt) {
                Ok(()) => vec![],
                Err(e) => vec![format!("Couldn't compress: {e}")],
            },
            format!("Created “{dest_name}”"),
        );
    }

    fn act_extract(self: &Rc<Self>) {
        let jobs: Vec<(PathBuf, PathBuf, String)> = self
            .selected_items()
            .into_iter()
            .filter(|i| !i.is_dir)
            .filter_map(|i| {
                let src = i.local_path.clone()?;
                let stem = crate::archive::strip_archive_ext(&i.name)?.to_string();
                let parent = i.file().parent()?;
                let dest = fileops::unique_child(&parent, &stem, false).path()?;
                let dname = dest.file_name()?.to_string_lossy().into_owned();
                Some((src, dest, dname))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.st.borrow_mut().pending_select = Some(jobs.iter().map(|j| j.2.clone()).collect());
        let msg = if jobs.len() == 1 { format!("Extracted to “{}”", jobs[0].2) } else { format!("Extracted {} archives", jobs.len()) };
        self.show_banner("Extracting…", false);
        self.run_op(
            move || {
                jobs.iter()
                    .filter_map(|(src, dest, _)| {
                        crate::archive::extract(src, dest).err().map(|e| {
                            format!("{}: {e}", src.file_name().unwrap_or_default().to_string_lossy())
                        })
                    })
                    .collect()
            },
            msg,
        );
    }

    fn act_bookmark(self: &Rc<Self>, folder: &gio::File) {
        if integration::add_bookmark(folder) {
            for win in shared().windows.borrow().iter() {
                win.build_pane();
            }
            self.show_banner(&format!("Pinned “{}” to the pane", Self::folder_label(folder)), false);
        } else {
            self.show_banner("Already pinned", false);
        }
    }

    // ------------------------------------------------------------ ops
    fn run_op(self: &Rc<Self>, work: impl FnOnce() -> Vec<String> + Send + 'static, done_msg: String) {
        let w = self.weak();
        glib::spawn_future_local(async move {
            let errs = gio::spawn_blocking(work).await.unwrap_or_else(|_| vec!["The operation failed".into()]);
            let s = up!(w);
            if let Some(first) = errs.first() {
                let more = if errs.len() > 1 { format!(" (+{} more)", errs.len() - 1) } else { String::new() };
                s.show_banner(&format!("{first}{more}"), true);
            } else {
                s.show_banner(&done_msg, false);
            }
            s.load(true);
        });
    }

    pub fn show_banner(&self, text: &str, error: bool) {
        self.banner.set_text(text);
        if error {
            self.banner.add_css_class("error");
        } else {
            self.banner.remove_css_class("error");
        }
        self.banner_revealer.set_reveal_child(true);
        let generation = self.banner_gen.get() + 1;
        self.banner_gen.set(generation);
        let rev = self.banner_revealer.downgrade();
        let ms = if error { 5000 } else { 2500 };
        let shown_gen = generation;
        let gen_cell = self.banner_gen.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            if gen_cell.get() == shown_gen {
                if let Some(r) = rev.upgrade() {
                    r.set_reveal_child(false);
                }
            }
        });
    }
}

const SHORTCUTS: &str = "Enter  open    ·    Backspace / Alt+Up  parent folder\n\
Alt+Left / Alt+Right  back / forward (mouse side buttons too)\n\
Ctrl+L  type a location    ·    Ctrl+F or just start typing  filter\n\
Ctrl+C / Ctrl+X / Ctrl+V  copy / cut / paste\n\
F2  rename    ·    Delete  trash    ·    Shift+Delete  delete\n\
Ctrl+Shift+N  new folder    ·    Ctrl+N  new window    ·    Ctrl+W  close\n\
Ctrl+H  hidden files    ·    Ctrl+1 / Ctrl+2  tiles / details\n\
Ctrl+D  pin folder to pane    ·    F4  terminal here    ·    F5  reload";

fn main_menu() -> gio::Menu {
    let m = gio::Menu::new();
    let s1 = gio::Menu::new();
    s1.append(Some("New Folder…"), Some("win.new-folder"));
    s1.append(Some("New Window"), Some("win.new-window"));
    s1.append(Some("Open Terminal Here"), Some("win.open-terminal"));
    m.append_section(None, &s1);
    m.append_section(None, &sort_menu());
    let s3 = gio::Menu::new();
    s3.append(Some("Show Hidden Files"), Some("win.show-hidden"));
    s3.append(Some("Pin Folder to Pane"), Some("win.bookmark"));
    s3.append(Some("Reload"), Some("win.reload"));
    m.append_section(None, &s3);
    let s4 = gio::Menu::new();
    s4.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
    s4.append(Some("About Rusty"), Some("app.about"));
    m.append_section(None, &s4);
    m
}

fn sort_menu() -> gio::Menu {
    let s = gio::Menu::new();
    for (label, key) in [("Sort by Name", "name"), ("Sort by Date Modified", "modified"), ("Sort by Size", "size"), ("Sort by Type", "type")] {
        s.append(Some(label), Some(&format!("win.sort::{key}")));
    }
    s.append(Some("Reverse Order"), Some("win.sort-reverse"));
    s
}

fn show_thumb(p: &TileParts, tex: Option<&gdk::Texture>) {
    match tex {
        Some(t) => {
            p.pic.set_paintable(Some(t));
            p.pic.set_visible(true);
            p.icon.set_visible(false);
            p.meta.set_visible(false);
            p.name.add_css_class("on-image");
        }
        None => {
            p.pic.set_paintable(None::<&gdk::Paintable>);
            p.pic.set_visible(false);
            p.icon.set_visible(true);
            p.meta.set_visible(true);
            p.name.remove_css_class("on-image");
        }
    }
}

fn add_drag_source(widget: &impl IsA<gtk::Widget>, li: &gtk::ListItem, weak: &Weak<Win>) {
    let src = gtk::DragSource::builder().actions(gdk::DragAction::COPY | gdk::DragAction::MOVE).build();
    let li = li.downgrade();
    let w = weak.clone();
    src.connect_prepare(move |_, _, _| {
        let s = w.upgrade()?;
        let li = li.upgrade()?;
        let pos = li.position();
        if pos == gtk::INVALID_LIST_POSITION {
            return None;
        }
        if !s.selection.is_selected(pos) {
            s.selection.select_item(pos, true);
        }
        let files: Vec<gio::File> = s.selected_items().iter().map(|i| i.file()).collect();
        if files.is_empty() {
            return None;
        }
        Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
    });
    let wd = widget.as_ref().downgrade();
    src.connect_drag_begin(move |s, _| {
        if let Some(wd) = wd.upgrade() {
            s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&wd))), 10, 10);
        }
    });
    widget.add_controller(src);
}

fn tile_setup(li: &gtk::ListItem, weak: &Weak<Win>) {
    let ov = gtk::Overlay::new();
    ov.add_css_class("tile");
    ov.set_overflow(gtk::Overflow::Hidden); // clip thumbnails to rounded tiles (Aero)
    let base = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    base.set_size_request(TILE, TILE);
    ov.set_child(Some(&base));
    let pic = gtk::Picture::builder().can_shrink(true).visible(false).content_fit(gtk::ContentFit::Cover).build();
    ov.add_overlay(&pic);
    let icon = gtk::Image::builder()
        .pixel_size(46)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_bottom(18)
        .build();
    icon.add_css_class("tile-icon");
    ov.add_overlay(&icon);
    let meta = gtk::Label::builder().halign(gtk::Align::End).valign(gtk::Align::Start).build();
    meta.add_css_class("tile-meta");
    ov.add_overlay(&meta);
    let name = gtk::Label::builder()
        .xalign(0.0)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::End)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .lines(2)
        .ellipsize(pango::EllipsizeMode::End)
        .max_width_chars(14)
        .width_chars(14)
        .build();
    name.add_css_class("tile-name");
    ov.add_overlay(&name);
    unsafe {
        ov.set_data("slate-parts", TileParts { pic, icon, meta, name });
    }
    set_list_item(&ov, li);
    add_drag_source(&ov, li, weak);
    li.set_child(Some(&ov));
}

fn name_setup(li: &gtk::ListItem, weak: &Weak<Win>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let sq = gtk::Box::builder().valign(gtk::Align::Center).hexpand(false).width_request(28).height_request(28).build();
    sq.add_css_class("square-icon");
    let img = gtk::Image::builder()
        .pixel_size(16)
        .hexpand(true)
        .vexpand(true)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    sq.append(&img);
    row.append(&sq);
    let lbl = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::Middle).build();
    row.append(&lbl);
    set_list_item(&row, li);
    add_drag_source(&row, li, weak);
    li.set_child(Some(&row));
}

fn name_bind(li: &gtk::ListItem) {
    let Some(row) = li.child().and_downcast::<gtk::Box>() else { return };
    let Some(it) = li.item().as_ref().and_then(item_of) else { return };
    let Some(sq) = row.first_child().and_downcast::<gtk::Box>() else { return };
    let Some(img) = sq.first_child().and_downcast::<gtk::Image>() else { return };
    let Some(lbl) = sq.next_sibling().and_downcast::<gtk::Label>() else { return };
    set_kind_class(&sq, it.kind);
    match it.gicon() {
        Some(i) => img.set_from_gicon(&i),
        None => img.set_icon_name(Some("text-x-generic-symbolic")),
    }
    lbl.set_text(&it.display);
    row.set_opacity(if it.hidden { 0.6 } else { 1.0 });
}

/// App-level actions and keyboard accelerators.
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

    for (action, accels) in [
        ("win.back", &["<Alt>Left"][..]),
        ("win.forward", &["<Alt>Right"]),
        ("win.up", &["<Alt>Up"]),
        ("win.location", &["<Control>l"]),
        ("win.search", &["<Control>f"]),
        ("win.new-window", &["<Control>n"]),
        ("win.new-folder", &["<Control><Shift>n"]),
        ("win.show-hidden", &["<Control>h"]),
        ("win.reload", &["F5", "<Control>r"]),
        ("win.view-tiles", &["<Control>1"]),
        ("win.view-list", &["<Control>2"]),
        ("win.bookmark", &["<Control>d"]),
        ("win.open-terminal", &["F4"]),
        ("win.rename", &["F2"]),
        ("win.close", &["<Control>w"]),
        ("app.quit", &["<Control>q"]),
    ] {
        app.set_accels_for_action(action, accels);
    }
}
