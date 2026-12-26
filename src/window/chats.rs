//! The "Recent chats" panel: files and folders that coding agents touched in
//! their recent sessions, floating just right of the pane. Each chat can be
//! resumed in a terminal or its app; each file can be shown in Rusty or opened.

use super::*;
use crate::chats::{self, Chat, Mention, Resume};

type MenuFn = Box<dyn Fn(&Rc<Win>)>;

/// Mentions shown per chat before "Show N more".
const FIRST_MENTIONS: usize = 5;

/// The panel's revealer (added over the main area) and the box its chats go in.
pub(super) fn build_panel(weak: &Weak<Win>) -> (gtk::Revealer, gtk::Box) {
    let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(340).build();
    panel.add_css_class("chats-panel");

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    head.add_css_class("chats-head");
    let titles = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    let title = gtk::Label::builder().label("Recent chats").xalign(0.0).build();
    title.add_css_class("chats-title");
    let sub = gtk::Label::builder().label("Files your agents read and changed").xalign(0.0).build();
    sub.add_css_class("dim");
    sub.add_css_class("chats-sub");
    titles.append(&title);
    titles.append(&sub);
    head.append(&titles);
    for (icon, tip) in [("view-refresh-symbolic", "Refresh"), ("window-close-symbolic", "Close (Esc)")] {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Start).build();
        let w = weak.clone();
        let refresh = icon == "view-refresh-symbolic";
        b.connect_clicked(move |_| {
            let Some(s) = w.upgrade() else { return };
            if refresh { s.refresh_chats() } else { s.close_chats() }
        });
        head.append(&b);
    }
    panel.append(&head);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    panel.append(&scroll);

    let keys = gtk::EventControllerKey::new();
    let w = weak.clone();
    keys.connect_key_pressed(move |_, key, _, _| match w.upgrade() {
        Some(s) if key == gdk::Key::Escape => {
            s.close_chats();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    panel.add_controller(keys);

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideRight)
        .transition_duration(160)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Fill)
        .child(&panel)
        .build();
    // Hidden, the revealer must not catch clicks meant for the files below.
    revealer.set_can_target(false);
    (revealer, list)
}

/// "5m ago", "3h ago", "Yesterday 14:02"…
fn ago(ts: u64) -> String {
    let now = crate::updates::now_secs();
    let d = (now.max(0) as u64).saturating_sub(ts);
    match d {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", d / 60),
        3600..43200 => format!("{}h ago", d / 3600),
        _ => fileops::human_time(ts),
    }
}

/// The path with the home folder written as ~.
fn tilde(p: &std::path::Path) -> String {
    let home = glib::home_dir();
    match p.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

impl Win {
    pub(super) fn toggle_chats(self: &Rc<Self>) {
        if self.chats_revealer.reveals_child() {
            self.close_chats();
        } else {
            self.open_chats();
        }
    }

    fn open_chats(self: &Rc<Self>) {
        self.chats_revealer.set_can_target(true);
        self.chats_revealer.set_reveal_child(true);
        self.mark_chats_button();
        self.refresh_chats();
    }

    pub(super) fn close_chats(self: &Rc<Self>) {
        if !self.chats_revealer.reveals_child() {
            return;
        }
        self.chats_revealer.set_reveal_child(false);
        self.chats_revealer.set_can_target(false);
        self.mark_chats_button();
        self.focus_view();
    }

    pub(super) fn mark_chats_button(&self) {
        let open = self.chats_revealer.reveals_child();
        if let Some(b) = &self.st.borrow().chats_button {
            if open { b.add_css_class("active") } else { b.remove_css_class("active") }
        }
    }

    /// Read the agents' session logs off the UI thread, then fill the panel.
    pub(super) fn refresh_chats(self: &Rc<Self>) {
        let generation = {
            let mut st = self.st.borrow_mut();
            st.chats_gen += 1;
            st.chats_gen
        };
        if self.chats_list.first_child().is_none() {
            self.chats_note("Looking through recent chats…");
        }
        let w = self.weak();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(chats::recent_chats).await;
            let Some(s) = w.upgrade() else { return };
            if s.st.borrow().chats_gen != generation {
                return;
            }
            s.fill_chats(res.unwrap_or_default());
        });
    }

    fn chats_note(&self, text: &str) {
        clear_box(&self.chats_list);
        let l = gtk::Label::builder().label(text).wrap(true).xalign(0.0).build();
        l.add_css_class("dim");
        l.add_css_class("chats-note");
        self.chats_list.append(&l);
    }

    fn fill_chats(self: &Rc<Self>, list: Vec<Chat>) {
        if list.is_empty() {
            self.chats_note("No files mentioned in the last 30 days of Claude Code, OpenCode or T3 chats. Files an agent reads or edits will show up here.");
            return;
        }
        clear_box(&self.chats_list);
        for chat in list {
            let card = self.chat_card(chat);
            self.chats_list.append(&card);
        }
    }

    fn chat_card(self: &Rc<Self>, chat: Chat) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("chat-card");

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        let title = gtk::Label::builder()
            .label(&chat.title)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        title.add_css_class("chat-title");
        title.set_tooltip_text(Some(&chat.title));
        let place = chat.cwd.as_deref().map(tilde).unwrap_or_default();
        let meta = gtk::Label::builder()
            .label(format!("{} · {}", chat.label(), ago(chat.updated)))
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        meta.add_css_class("dim");
        meta.add_css_class("chat-meta");
        texts.append(&title);
        texts.append(&meta);
        if !place.is_empty() {
            let p = gtk::Label::builder().label(&place).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
            p.add_css_class("dim");
            p.add_css_class("chat-meta");
            p.set_tooltip_text(Some(&place));
            texts.append(&p);
        }
        top.append(&texts);

        let resume = gtk::Button::builder()
            .label("Resume")
            .valign(gtk::Align::Start)
            .tooltip_text(format!("Continue this chat ({})", chat.label()))
            .build();
        resume.add_css_class("chat-resume");
        let w = self.weak();
        let c = chat.clone();
        resume.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                s.resume_chat(&c);
            }
        });
        top.append(&resume);
        card.append(&top);

        let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        rows.add_css_class("chat-files");
        let more_rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let n = chat.mentions.len();
        for (i, m) in chat.mentions.iter().enumerate() {
            let row = self.mention_row(m, chat.cwd.as_deref());
            if i < FIRST_MENTIONS { rows.append(&row) } else { more_rows.append(&row) }
        }
        card.append(&rows);
        if n > FIRST_MENTIONS {
            let rev = gtk::Revealer::builder().child(&more_rows).build();
            card.append(&rev);
            let more = gtk::Button::with_label(&format!("Show {} more", n - FIRST_MENTIONS));
            more.add_css_class("chat-more");
            more.set_halign(gtk::Align::Start);
            more.connect_clicked(move |b| {
                let open = !rev.reveals_child();
                rev.set_reveal_child(open);
                b.set_label(&if open { "Show fewer".to_string() } else { format!("Show {} more", n - FIRST_MENTIONS) });
            });
            card.append(&more);
        }
        card
    }

    fn mention_row(self: &Rc<Self>, m: &Mention, cwd: Option<&std::path::Path>) -> gtk::Button {
        let name = m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| m.path.display().to_string());
        let ctype = fileops::content_type_of(&m.path, m.is_dir);
        let kind = fileops::kind_for(&ctype, m.is_dir);

        let b = gtk::Button::new();
        b.add_css_class("chat-file");
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let square = gtk::Box::builder().width_request(24).height_request(24).valign(gtk::Align::Center).hexpand(false).build();
        square.add_css_class("square-icon");
        square.add_css_class(kind.css_class());
        square.append(
            &gtk::Image::builder()
                .gicon(&gio::content_type_get_symbolic_icon(&ctype))
                .pixel_size(14)
                .hexpand(true)
                .halign(gtk::Align::Center)
                .build(),
        );
        bx.append(&square);

        let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        let nl = gtk::Label::builder().label(&name).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
        nl.add_css_class("chat-file-name");
        // Where it is, relative to the chat's folder when inside it.
        let parent = m.path.parent().unwrap_or(&m.path);
        let where_ = match cwd.and_then(|c| parent.strip_prefix(c).ok()) {
            Some(rel) if rel.as_os_str().is_empty() => "project folder".to_string(),
            Some(rel) => rel.display().to_string(),
            None => tilde(parent),
        };
        let wl = gtk::Label::builder().label(&where_).xalign(0.0).ellipsize(pango::EllipsizeMode::Start).build();
        wl.add_css_class("dim");
        wl.add_css_class("chat-file-where");
        texts.append(&nl);
        texts.append(&wl);
        bx.append(&texts);

        if m.edited {
            let tag = gtk::Label::new(Some("edited"));
            tag.add_css_class("chat-tag");
            tag.set_valign(gtk::Align::Center);
            bx.append(&tag);
        }
        b.set_child(Some(&bx));

        if !m.exists {
            b.add_css_class("gone");
            b.set_tooltip_text(Some(&format!("{} no longer exists. Click to open the folder it was in.", m.path.display())));
        } else {
            b.set_tooltip_text(Some(&format!("{}\nClick to show it in Rusty, right-click for more", m.path.display())));
        }

        let w = self.weak();
        let m2 = m.clone();
        b.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                s.show_mention(&m2);
            }
        });
        let g = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let w = self.weak();
        let m2 = m.clone();
        g.connect_pressed(glib::clone!(#[weak] b, move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(s) = w.upgrade() {
                s.mention_menu(&b, &m2, x, y);
            }
        }));
        b.add_controller(g);
        b
    }

    /// Show the item in this window: a folder opens, a file is selected in its folder.
    fn show_mention(self: &Rc<Self>, m: &Mention) {
        let (folder, select) = if m.exists && m.is_dir {
            (m.path.clone(), Select::none())
        } else {
            let Some(parent) = m.path.parent() else { return };
            // A deleted file: the nearest folder that still exists.
            let mut parent = parent.to_path_buf();
            while !parent.is_dir() {
                match parent.parent() {
                    Some(p) => parent = p.to_path_buf(),
                    None => return,
                }
            }
            let sel = if m.exists { file_name(&gio::File::for_path(&m.path)).map(Select::one).unwrap_or_else(Select::none) } else { Select::none() };
            (parent, sel)
        };
        self.close_chats();
        self.navigate(gio::File::for_path(folder), true, select);
        if !m.exists {
            self.show_banner(&format!("“{}” no longer exists", m.path.display()), true);
        }
    }

    fn mention_menu(self: &Rc<Self>, b: &gtk::Button, m: &Mention, x: f64, y: f64) {
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let entry = |label: &str, f: MenuFn| {
            let e = gtk::Button::with_label(label);
            e.add_css_class("flat");
            if let Some(l) = e.child().and_downcast::<gtk::Label>() {
                l.set_xalign(0.0);
            }
            let w = self.weak();
            e.connect_clicked(glib::clone!(#[weak] pop, move |_| {
                pop.popdown();
                if let Some(s) = w.upgrade() {
                    f(&s);
                }
            }));
            bx.append(&e);
        };
        let m1 = m.clone();
        entry(if m.is_dir { "Open folder" } else { "Show in folder" }, Box::new(move |s| s.show_mention(&m1)));
        if m.exists && !m.is_dir {
            let p = m.path.clone();
            entry(
                "Open",
                Box::new(move |s| {
                    let ctx = WidgetExt::display(&s.window).app_launch_context();
                    if let Err(e) = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&p).uri(), Some(&ctx)) {
                        s.show_banner(&format!("Couldn't open it: {}", e.message()), true);
                    }
                }),
            );
        }
        if m.exists && m.is_dir {
            let p = m.path.clone();
            entry("Open in new window", Box::new(move |s| crate::new_window(&s.app, Some(gio::File::for_path(&p)), Select::none())));
        }
        let p = m.path.clone();
        entry(
            "Copy path",
            Box::new(move |s| {
                s.window.clipboard().set_text(&p.to_string_lossy());
                s.show_banner("Path copied", false);
            }),
        );
        pop.set_child(Some(&bx));
        popup_at(&pop, b, x, y);
    }

    fn resume_chat(&self, chat: &Chat) {
        let dir = chat.cwd.clone().filter(|d| d.is_dir()).unwrap_or_else(glib::home_dir);
        let terminal = |argv: Vec<String>| crate::desktop::run_in_terminal(&dir, &argv).map(|()| "a terminal");
        let r = chat.harness().resume(chat).and_then(|r| match r {
            Resume::Terminal(argv) => terminal(argv),
            Resume::App { link, scheme, app, in_terminal } => match (gio::AppInfo::default_for_uri_scheme(scheme), in_terminal) {
                (Some(info), _) => info
                    .launch_uris(&[link.as_str()], gio::AppLaunchContext::NONE)
                    .map(|()| app)
                    .map_err(|e| format!("Couldn't open {app}: {e}")),
                (None, Some(argv)) => terminal(argv),
                (None, None) => Err(format!("Install the {app} desktop app to continue this chat")),
            },
        });
        match r {
            Ok(place) => self.show_banner(&format!("Resuming “{}” in {place}", chat.title), false),
            Err(e) => self.show_banner(&e, true),
        }
    }
}
