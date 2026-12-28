//! Building the window's widgets.

use super::{State, Win, ai, chats, completion::Completion, menus, personalize, picker, smart_drop, views};
use crate::fileops::FileItem;
use crate::settings::{SortKey, View};
use crate::shared;

use gtk::{gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// The header bar buttons the window keeps, built by `header_bar`.
struct HeaderButtons {
    persona: gtk::MenuButton,
    btn_tiles: gtk::ToggleButton,
    btn_list: gtk::ToggleButton,
    btn_search: gtk::ToggleButton,
}

/// The banner and status bar labels, built by `status_area`.
struct StatusArea {
    banner_revealer: gtk::Revealer,
    banner_box: gtk::Box,
    banner: gtk::Label,
    banner_stop: gtk::Button,
    status: gtk::Label,
    free: gtk::Label,
}

/// The views' models and widgets, built by `file_views`.
struct FileViews {
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    selection: gtk::MultiSelection,
    grid: gtk::GridView,
    details: gtk::ColumnView,
    sort_cols: Vec<(SortKey, gtk::ColumnViewColumn)>,
    sort_probe: Rc<Cell<Option<SortKey>>>,
    view_stack: gtk::Stack,
    empty: gtk::Label,
    ctx_popover: gtk::PopoverMenu,
}

impl Win {
    pub(super) fn build(
        app: &gtk::Application,
        window: gtk::ApplicationWindow,
        weak: &Weak<Win>,
        folder: gio::File,
        pick: Option<picker::Picker>,
    ) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let hdr = header_bar(&window, &root, pick.is_some());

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
        let smart_zone = smart_drop::build_zone();
        overlay.add_overlay(&smart_zone);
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
        let completion = Completion::new(&loc_entry, &window, folder.clone());
        main.append(&crumb_stack);

        let search_revealer = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideDown).build();
        let sbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sbox.add_css_class("searchbar");
        let search = gtk::SearchEntry::builder().hexpand(true).placeholder_text("Filter this folder").build();
        search.set_key_capture_widget(Some(&window));
        sbox.append(&search);
        search_revealer.set_child(Some(&sbox));
        main.append(&search_revealer);

        let fv = file_views(&main, weak);
        let sa = status_area(&main);
        if let Some(p) = &pick {
            main.append(&p.bar);
        }

        let win = Win {
            window,
            app: app.clone(),
            cur: RefCell::new(folder),
            heading,
            crumbs,
            crumb_stack,
            loc_entry,
            completion,
            search_revealer,
            search,
            btn_search: hdr.btn_search,
            btn_tiles: hdr.btn_tiles,
            btn_list: hdr.btn_list,
            store: fv.store,
            filter: fv.filter,
            selection: fv.selection,
            grid: fv.grid,
            details: fv.details,
            sort_cols: fv.sort_cols,
            syncing_header: Cell::new(false),
            sort_probe: fv.sort_probe,
            view_stack: fv.view_stack,
            empty: fv.empty,
            ctx_popover: fv.ctx_popover,
            banner_revealer: sa.banner_revealer,
            banner_box: sa.banner_box,
            banner: sa.banner,
            banner_stop: sa.banner_stop,
            status: sa.status,
            free: sa.free,
            pane,
            chats_revealer,
            chats_list,
            smart_zone,
            swatches: RefCell::new(vec![]),
            volume_monitor: gio::VolumeMonitor::get(),
            pick,
            banner_gen: Rc::new(Cell::new(0)),
            cells: views::Cells::default(),
            st: RefCell::new(State::default()),
        };
        let persona = win.personalize_popover(weak);
        crate::style::tail_when_composited(&persona);
        hdr.persona.set_popover(Some(&persona));
        win
    }
}

/// The header bar (inside `root` with a system titlebar, else as the titlebar).
/// A picker's has no terminal, AI, Personalize or menu buttons.
fn header_bar(window: &gtk::ApplicationWindow, root: &gtk::Box, picking: bool) -> HeaderButtons {
    let hb = gtk::HeaderBar::new();
    hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    if shared().settings.borrow().system_titlebar {
        // Let the window manager draw the frame so it matches the others;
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
        ("go-home-symbolic", "Home (Alt+Home)", "win.home"),
    ] {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).action_name(action).valign(gtk::Align::Center).build();
        b.add_css_class("nav");
        if action == "win.up" {
            b.add_css_class("up");
        }
        hb.pack_start(&b);
    }

    // Everyday folder commands, right beside the navigation buttons.
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tools.add_css_class("header-tools");
    for (icon, tip, action) in [
        ("view-refresh-symbolic", "Reload (F5)", "win.reload"),
        ("folder-new-symbolic", "New Folder (Ctrl+Shift+N)", "win.new-folder"),
        ("utilities-terminal-symbolic", "Open Terminal Here (F4)", "win.open-terminal"),
    ] {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).action_name(action).valign(gtk::Align::Center).build();
        b.set_visible(!(picking && action == "win.open-terminal"));
        tools.append(&b);
    }
    let ask = gtk::MenuButton::builder()
        .label("Ask AI")
        .tooltip_text("Summarize, explain, tidy up, rename or search this folder with AI")
        .valign(gtk::Align::Center)
        .menu_model(&ai::ask_menu(false, true))
        .visible(!picking)
        .build();
    ask.add_css_class("ask-ai");
    tools.append(&ask);
    hb.pack_start(&tools);

    let more = gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Menu").visible(!picking).build();
    more.set_menu_model(Some(&menus::main_menu()));
    hb.pack_end(&more);
    for menu in [&ask, &more] {
        if let Some(pop) = menu.popover() {
            crate::style::tail_when_composited(&pop);
        }
    }

    let persona = gtk::MenuButton::builder().tooltip_text("Personalize").visible(!picking).build();
    persona.set_child(Some(&personalize::glyph()));
    hb.pack_end(&persona);

    let btn_list = gtk::ToggleButton::builder().icon_name("view-list-symbolic").tooltip_text("Details (Ctrl+2)").build();
    let btn_tiles = gtk::ToggleButton::builder().icon_name("view-grid-symbolic").tooltip_text("Tiles (Ctrl+1)").build();
    btn_list.set_group(Some(&btn_tiles));
    hb.pack_end(&btn_list);
    hb.pack_end(&btn_tiles);
    let btn_search = gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text("Search (Ctrl+F)").build();
    hb.pack_end(&btn_search);

    HeaderButtons { persona, btn_tiles, btn_list, btn_search }
}

/// The folder's models, the tiles and details views and the right-click menu,
/// added to `main`.
fn file_views(main: &gtk::Box, weak: &Weak<Win>) -> FileViews {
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
            if s.pick.as_ref().is_some_and(|p| !p.shows(&it)) {
                return false;
            }
            let q = s.search.text().trim().to_lowercase();
            q.is_empty() || it.display.to_lowercase().contains(&q)
        })
    };
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::MultiSelection::new(Some(filtered));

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

    let ctx_popover = gtk::PopoverMenu::from_model_full(&gio::Menu::new(), gtk::PopoverMenuFlags::NESTED);
    ctx_popover.set_has_arrow(false);
    // Its corner at the pointer. Opening to the right rather than below lets
    // GTK move a tall menu up to fit the screen, instead of cutting it off.
    // Submenus fly out: sliding in, a short one would leave part of the
    // window unpainted (black without a compositor).
    ctx_popover.set_position(gtk::PositionType::Right);
    ctx_popover.set_valign(gtk::Align::Start);
    ctx_popover.set_parent(&view_stack);

    FileViews { store, filter, selection, grid, details, sort_cols, sort_probe, view_stack, empty, ctx_popover }
}

/// The banner and the status bar, added to the bottom of `main`.
fn status_area(main: &gtk::Box) -> StatusArea {
    let banner_revealer = gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideUp).build();
    let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    banner_box.add_css_class("banner");
    let banner = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).build();
    // Shown while a long job that can be stopped runs.
    let banner_stop = gtk::Button::builder().label("Stop").valign(gtk::Align::Center).visible(false).build();
    banner_box.append(&banner);
    banner_box.append(&banner_stop);
    banner_revealer.set_child(Some(&banner_box));
    main.append(&banner_revealer);

    let sb = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sb.add_css_class("statusbar");
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    let free = gtk::Label::builder().xalign(1.0).build();
    sb.append(&status);
    sb.append(&free);
    main.append(&sb);

    StatusArea { banner_revealer, banner_box, banner, banner_stop, status, free }
}
