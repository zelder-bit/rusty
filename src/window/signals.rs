//! Signal hookups for the window's widgets, and what clicks and activations do.

use super::{Select, Win, item_of};
use crate::fileops::FileItem;
use crate::launch::Runs;
use crate::settings::View;
use crate::shared;

use gtk::{gdk, gio, glib, prelude::*};
use std::rc::Rc;

impl Win {
    pub(super) fn connect_signals(self: &Rc<Self>) {
        self.connect_toolbar();
        self.connect_location_entry();
        self.connect_file_views();
        self.connect_window();
    }

    /// The view toggles, the search toggle and the filter entry.
    fn connect_toolbar(self: &Rc<Self>) {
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
    }

    /// The typed-location entry: Enter goes there, Escape closes the list of
    /// matches, then goes back to the breadcrumbs.
    fn connect_location_entry(self: &Rc<Self>) {
        let w = self.weak();
        self.loc_entry.connect_activate(glib::clone!(#[strong] w, move |e| {
            let Some(s) = w.upgrade() else { return };
            match s.completion.picked() {
                Some(folder) => {
                    s.navigate(folder, true, Select::none());
                    s.focus_view();
                }
                None => s.on_location(&e.text()),
            }
        }));
        let lk = gtk::EventControllerKey::new();
        lk.connect_key_pressed(glib::clone!(#[strong] w, move |_, key, _, _| {
            match w.upgrade() {
                Some(s) if key == gdk::Key::Escape => {
                    if !s.completion.close() {
                        s.crumb_stack.set_visible_child_name("crumbs");
                        s.focus_view();
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        }));
        self.loc_entry.add_controller(lk);
    }

    /// The tiles and details views: selection, activation, clicks and drops.
    fn connect_file_views(self: &Rc<Self>) {
        let w = self.weak();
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

        // Rubber-band selection only from empty space. The views start a
        // rubber band on any drag, even one that begins on an item, and it
        // beat the items' own drag source, so files couldn't be dragged out.
        // This runs before the views see the press (capture phase on their
        // parent), so a drag that starts on an item drags the selection.
        let band = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).build();
        band.connect_pressed(glib::clone!(#[strong] w, move |_, _, x, y| {
            if let Some(s) = w.upgrade() {
                let on_item = s.list_item_at(x, y).is_some();
                s.grid.set_enable_rubberband(!on_item);
                s.details.set_enable_rubberband(!on_item);
            }
        }));
        self.view_stack.add_controller(band);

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
    }

    /// Window-wide keys and mouse buttons, mounts coming and going, and closing.
    fn connect_window(self: &Rc<Self>) {
        let w = self.weak();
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
            let picking = w.upgrade().is_some_and(|s| s.pick.is_some());
            if !win.is_maximized() && !picking {
                let (ww, hh) = win.default_size();
                if ww > 0 && hh > 0 {
                    sh.settings.borrow_mut().window = (ww, hh);
                }
            }
            sh.settings.borrow().save();
            if let Some(s) = w.upgrade() {
                s.cancel_pick();
                if let Some(m) = s.st.borrow_mut().monitor.take() {
                    m.cancel();
                }
                s.ctx_popover.unparent();
                s.completion.unparent();
                sh.windows.borrow_mut().retain(|x| !Rc::ptr_eq(x, &s));
            }
            glib::Propagation::Proceed
        }));
    }

    fn activate_pos(self: &Rc<Self>, pos: u32) {
        if let Some(it) = self.selection.item(pos).as_ref().and_then(item_of) {
            self.open_item(&it, None);
        }
    }

    pub(super) fn open_item(self: &Rc<Self>, it: &FileItem, app: Option<gio::AppInfo>) {
        if it.is_dir && app.is_none() {
            self.navigate(it.location(), true, Select::none());
            return;
        }
        if self.pick.is_some() {
            self.activate_in_picker(it);
            return;
        }
        if let (None, Some((kind @ (Runs::AppImage | Runs::Program), path))) = (&app, self.runnable(it)) {
            self.run_item(it, kind, path);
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
        // GTK adds the lines between sections once it's idle. Opening the menu
        // before that makes it too short by their height, hiding the last item.
        let menu = self.ctx_popover.clone();
        glib::idle_add_local_once(move || {
            if menu.parent().is_some() {
                menu.popup();
            }
        });
    }
}
