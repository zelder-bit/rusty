//! The navigation pane: Places, Pinned (GTK/Thunar bookmarks) and Devices.

use super::*;
use crate::integration;

/// What a pane row does when clicked.
enum PaneTarget {
    /// Open a folder. `pinned` rows can be unpinned with a right-click.
    Folder { file: gio::File, pinned: bool },
    /// Mount a volume that isn't mounted yet, then open it.
    Volume(gio::Volume),
    /// Show or hide the recent chats panel.
    Chats,
}

struct PaneRow<'a> {
    label: &'a str,
    icon: gio::Icon,
    target: PaneTarget,
    /// Mount that gets an eject button.
    eject: Option<gio::Mount>,
}

fn themed(name: &str) -> gio::Icon {
    gio::ThemedIcon::new(name).upcast()
}

/// Every place appears once: compare canonical paths (or URIs when not local).
fn place_key(f: &gio::File) -> String {
    match f.path() {
        Some(p) => std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned(),
        None => f.uri().trim_end_matches('/').to_string(),
    }
}

impl Win {
    pub(super) fn build_pane(self: &Rc<Self>) {
        clear_box(&self.pane);
        let mut buttons = vec![];
        let mut seen = HashSet::new();
        let mut first_time = |f: &gio::File| seen.insert(place_key(f));

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("pane-header");
        header.append(&gtk::Image::builder().icon_name("rusty").pixel_size(32).build());
        let title = gtk::Label::builder().label("Rusty").xalign(0.0).build();
        title.add_css_class("pane-title");
        header.append(&title);
        self.pane.append(&header);

        let mut add = |row: PaneRow| {
            let file = match &row.target {
                PaneTarget::Folder { file, .. } => Some(file.clone()),
                PaneTarget::Volume(_) | PaneTarget::Chats => None,
            };
            let chats = matches!(row.target, PaneTarget::Chats);
            let b = self.pane_row(row);
            if chats {
                self.st.borrow_mut().chats_button = Some(b.clone());
            } else {
                buttons.push((b, file));
            }
        };

        // ---- Places
        self.pane_section("PLACES");
        let home = gio::File::for_path(glib::home_dir());
        first_time(&home);
        add(PaneRow {
            label: "Home",
            icon: themed("user-home-symbolic"),
            target: PaneTarget::Folder { file: home, pinned: false },
            eject: None,
        });
        for (dir, icon) in [
            (glib::UserDirectory::Desktop, "user-desktop-symbolic"),
            (glib::UserDirectory::Documents, "folder-documents-symbolic"),
            (glib::UserDirectory::Downloads, "folder-download-symbolic"),
            (glib::UserDirectory::Pictures, "folder-pictures-symbolic"),
            (glib::UserDirectory::Music, "folder-music-symbolic"),
            (glib::UserDirectory::Videos, "folder-videos-symbolic"),
        ] {
            let Some(p) = glib::user_special_dir(dir).filter(|p| p.is_dir()) else { continue };
            let file = gio::File::for_path(&p);
            if first_time(&file) {
                let label = fileops::base(&file);
                add(PaneRow { label: &label, icon: themed(icon), target: PaneTarget::Folder { file, pinned: false }, eject: None });
            }
        }
        let trash = gio::File::for_uri("trash:///");
        first_time(&trash);
        add(PaneRow {
            label: "Trash",
            icon: themed("user-trash-symbolic"),
            target: PaneTarget::Folder { file: trash, pinned: false },
            eject: None,
        });

        // ---- Pinned: bookmarks not already shown, whose folder still exists
        let pins: Vec<(gio::File, String)> = integration::read_bookmarks()
            .into_iter()
            .filter(|(f, _)| f.path().is_none_or(|p| p.is_dir()))
            .filter(|(f, _)| first_time(f))
            .collect();
        if !pins.is_empty() {
            self.pane_section("PINNED");
            for (file, label) in pins {
                let icon = if file.path().is_some() { "folder-symbolic" } else { "folder-remote-symbolic" };
                add(PaneRow { label: &label, icon: themed(icon), target: PaneTarget::Folder { file, pinned: true }, eject: None });
            }
        }

        // ---- Agents: only once a coding agent has left sessions on disk
        self.st.borrow_mut().chats_button = None;
        if crate::chats::any_available() {
            self.pane_section("AGENTS");
            add(PaneRow {
                label: "Recent chats",
                icon: gio::ThemedIcon::from_names(&["chat-symbolic", "user-available-symbolic", "mail-message-new-symbolic"]).upcast(),
                target: PaneTarget::Chats,
                eject: None,
            });
        }

        // ---- Devices
        self.pane_section("DEVICES");
        let root = gio::File::for_path("/");
        first_time(&root);
        add(PaneRow {
            label: "File System",
            icon: themed("drive-harddisk-symbolic"),
            target: PaneTarget::Folder { file: root, pinned: false },
            eject: None,
        });
        for mount in self.volume_monitor.mounts() {
            let file = mount.root();
            if mount.is_shadowed() || !first_time(&file) {
                continue;
            }
            let eject = (mount.can_eject() || mount.can_unmount()).then(|| mount.clone());
            add(PaneRow {
                label: &mount.name(),
                icon: mount.symbolic_icon(),
                target: PaneTarget::Folder { file, pinned: false },
                eject,
            });
        }
        for vol in self.volume_monitor.volumes() {
            if vol.get_mount().is_none() && vol.can_mount() {
                add(PaneRow { label: &vol.name(), icon: vol.symbolic_icon(), target: PaneTarget::Volume(vol.clone()), eject: None });
            }
        }

        self.st.borrow_mut().pane_buttons = buttons;
        self.mark_pane();
        self.mark_chats_button();
    }

    /// Rebuild the pane in every window (after pinning or unpinning).
    pub(super) fn rebuild_all_panes() {
        for w in all_windows() {
            w.build_pane();
        }
    }

    fn pane_section(&self, label: &str) {
        let l = gtk::Label::builder().label(label).xalign(0.0).build();
        l.add_css_class("pane-section");
        self.pane.append(&l);
    }

    fn pane_row(self: &Rc<Self>, row: PaneRow) -> gtk::Button {
        let b = gtk::Button::new();
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        // Small accent square with a white glyph, like a mini tile.
        let square = gtk::Box::builder().width_request(28).height_request(28).valign(gtk::Align::Center).hexpand(false).build();
        square.add_css_class("pane-icon");
        square.append(&gtk::Image::builder().gicon(&row.icon).pixel_size(16).hexpand(true).halign(gtk::Align::Center).build());
        bx.append(&square);
        bx.append(&gtk::Label::builder().label(row.label).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        if let Some(mount) = row.eject {
            let e = gtk::Button::builder().icon_name("media-eject-symbolic").tooltip_text("Eject").build();
            let w = self.weak();
            e.connect_clicked(move |_| {
                if let Some(s) = w.upgrade() {
                    s.eject_mount(&mount);
                }
            });
            bx.append(&e);
        }
        b.set_child(Some(&bx));

        let w = self.weak();
        match row.target {
            PaneTarget::Chats => {
                b.set_tooltip_text(Some("Files your coding agents touched lately (Ctrl+Shift+A)"));
                b.connect_clicked(move |_| {
                    if let Some(s) = w.upgrade() {
                        s.toggle_chats();
                    }
                });
            }
            PaneTarget::Volume(vol) => {
                b.connect_clicked(move |_| {
                    if let Some(s) = w.upgrade() {
                        s.mount_volume(&vol);
                    }
                });
            }
            PaneTarget::Folder { file, pinned } => {
                b.connect_clicked(glib::clone!(#[strong] w, #[strong] file, move |_| {
                    if let Some(s) = w.upgrade() {
                        s.navigate(file.clone(), true, Select::none());
                    }
                }));
                let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
                drop.connect_drop(glib::clone!(#[strong] w, #[strong] file, move |_, v, _, _| {
                    match (w.upgrade(), v.get::<gdk::FileList>()) {
                        (Some(s), Ok(list)) => s.drop_files(list.files(), file.clone()),
                        _ => false,
                    }
                }));
                b.add_controller(drop);
                if pinned {
                    let g = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
                    g.connect_pressed(glib::clone!(#[strong] w, #[weak] b, move |_, _, x, y| {
                        if let Some(s) = w.upgrade() {
                            s.unpin_menu(&b, &file, x, y);
                        }
                    }));
                    b.add_controller(g);
                }
            }
        }
        self.pane.append(&b);
        b
    }

    fn unpin_menu(self: &Rc<Self>, b: &gtk::Button, f: &gio::File, x: f64, y: f64) {
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        let unpin = gtk::Button::with_label("Remove from pane");
        unpin.add_css_class("flat");
        unpin.connect_clicked(glib::clone!(#[strong] f, #[weak] pop, move |_| {
            pop.popdown();
            integration::remove_bookmark(&f);
            // Rebuilding destroys this button; do it after the click is handled.
            glib::idle_add_local_once(Win::rebuild_all_panes);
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

    pub(super) fn mark_pane(&self) {
        let cur = self.cur();
        for (b, f) in &self.st.borrow().pane_buttons {
            if f.as_ref().is_some_and(|f| f.equal(&cur)) {
                b.add_css_class("active");
            } else {
                b.remove_css_class("active");
            }
        }
    }

    fn eject_mount(self: &Rc<Self>, mount: &gio::Mount) {
        let op = gtk::MountOperation::new(Some(&self.window));
        let w = self.weak();
        let done = move |r: Result<(), glib::Error>| {
            let Some(s) = w.upgrade() else { return };
            match r {
                Ok(()) => s.show_banner("Safe to remove", false),
                Err(e) => s.show_banner(e.message(), true),
            }
            if !s.cur().query_exists(gio::Cancellable::NONE) {
                s.navigate(gio::File::for_path(glib::home_dir()), true, Select::none());
            }
        };
        if mount.can_eject() {
            mount.eject_with_operation(gio::MountUnmountFlags::NONE, Some(&op), gio::Cancellable::NONE, done);
        } else {
            mount.unmount_with_operation(gio::MountUnmountFlags::NONE, Some(&op), gio::Cancellable::NONE, done);
        }
    }

    fn mount_volume(self: &Rc<Self>, vol: &gio::Volume) {
        let op = gtk::MountOperation::new(Some(&self.window));
        let w = self.weak();
        let v = vol.clone();
        vol.mount(gio::MountMountFlags::NONE, Some(&op), gio::Cancellable::NONE, move |r| {
            let Some(s) = w.upgrade() else { return };
            match r {
                Ok(()) => {
                    if let Some(m) = v.get_mount() {
                        s.navigate(m.root(), true, Select::none());
                    }
                }
                Err(e) => s.show_banner(&format!("Couldn't mount {}: {}", v.name(), e.message()), true),
            }
        });
    }
}
