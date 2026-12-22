//! Flat modal dialogs: small ones (prompt / confirm / info) and a larger
//! scrollable one, built from the same parts.

use gtk::{gdk, glib, pango, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

pub struct DialogSpec<'a> {
    pub title: &'a str,
    pub body: Option<&'a str>,
    pub entry_text: Option<&'a str>,
    pub ok_label: &'a str,
    pub ok_style: &'a str,
    pub select_stem: bool,
    pub show_cancel: bool,
}

impl Default for DialogSpec<'_> {
    fn default() -> Self {
        Self {
            title: "",
            body: None,
            entry_text: None,
            ok_label: "OK",
            ok_style: "suggested",
            select_stem: false,
            show_cancel: true,
        }
    }
}

/// The OK callback, taken (once) by whichever button closes the dialog.
type PendingCallback = Rc<RefCell<Option<Box<dyn FnOnce(String)>>>>;

/// Show a dialog; `on_ok` gets the entry text (or empty string) when confirmed.
pub fn show(parent: &impl IsA<gtk::Window>, spec: DialogSpec, on_ok: impl FnOnce(String) + 'static) {
    let (win, bx) = frame(parent, 14);
    win.set_resizable(false);
    win.set_default_size(440, -1);
    bx.append(&title_label(spec.title));
    if let Some(body) = spec.body {
        let b = body_label(body);
        b.set_max_width_chars(56);
        bx.append(&b);
    }
    let entry = spec.entry_text.map(|t| {
        let e = gtk::Entry::builder().text(t).build();
        bx.append(&e);
        e
    });

    let row = button_row();
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label(spec.ok_label);
    ok.add_css_class(spec.ok_style);
    if spec.show_cancel {
        row.append(&cancel);
    }
    row.append(&ok);
    bx.append(&row);

    // Give keyboard focus back to whatever had it (e.g. the file view).
    let prev_focus = GtkWindowExt::focus(parent.upcast_ref::<gtk::Window>());
    let cb: PendingCallback = Rc::new(RefCell::new(Some(Box::new(on_ok))));
    let respond = {
        // Weak: the buttons that call this live in `win`, so a strong
        // reference here would keep the closed dialog in memory forever.
        let win = win.downgrade();
        let entry = entry.clone();
        let cb = cb.clone();
        Rc::new(move |accepted: bool| {
            let text = entry.as_ref().map(|e| e.text().to_string()).unwrap_or_default();
            let f = cb.borrow_mut().take();
            if let Some(win) = win.upgrade() {
                win.destroy();
            }
            if let Some(p) = &prev_focus {
                p.grab_focus();
            }
            if accepted {
                if let Some(f) = f {
                    f(text);
                }
            }
        })
    };
    {
        let r = respond.clone();
        cancel.connect_clicked(move |_| r(false));
    }
    {
        let r = respond.clone();
        ok.connect_clicked(move |_| r(true));
    }
    if let Some(e) = &entry {
        let r = respond.clone();
        e.connect_activate(move |_| r(true));
    }
    {
        let r = respond.clone();
        on_escape(&win, move || r(false));
    }
    win.present();

    match entry {
        Some(e) => {
            e.grab_focus();
            let text = spec.entry_text.unwrap_or_default().to_string();
            if spec.select_stem {
                let stem_len = crate::fileops::split_ext(&text).0.chars().count();
                glib::idle_add_local_once(move || e.select_region(0, stem_len as i32));
            }
        }
        None => {
            // Destructive confirmations default to the safe choice.
            if spec.ok_style == "destructive" && spec.show_cancel {
                cancel.grab_focus();
            } else {
                ok.grab_focus();
            }
        }
    }
}

/// A larger, scrollable flat dialog with a Close button, for AI results and settings.
pub struct ScrollDialog {
    pub window: gtk::Window,
    scroll: gtk::ScrolledWindow,
    pub buttons: gtk::Box,
}

impl ScrollDialog {
    pub fn new(parent: &impl IsA<gtk::Window>, title: &str, subtitle: &str) -> Self {
        let (window, bx) = frame(parent, 12);
        window.set_default_size(620, 520);
        window.add_css_class("ai-dialog");
        let t = title_label(title);
        t.set_ellipsize(pango::EllipsizeMode::Middle);
        bx.append(&t);
        if !subtitle.is_empty() {
            bx.append(&body_label(subtitle));
        }
        let scroll = gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        bx.append(&scroll);
        let buttons = button_row();
        let close = gtk::Button::with_label("Close");
        // Handlers hold the window weakly: a strong ref from inside it would
        // keep the whole dialog alive after it closes.
        close.connect_clicked(glib::clone!(#[weak] window, move |_| window.destroy()));
        buttons.append(&close);
        bx.append(&buttons);
        on_escape(&window, glib::clone!(#[weak] window, move || window.destroy()));
        ScrollDialog { window, scroll, buttons }
    }

    pub fn set_content(&self, w: &impl IsA<gtk::Widget>) {
        self.scroll.set_child(Some(w));
    }

    /// Turn "Close" into "Cancel" and add a main button.
    pub fn add_ok(&self, label: &str) -> gtk::Button {
        if let Some(close) = self.buttons.first_child().and_downcast::<gtk::Button>() {
            close.set_label("Cancel");
        }
        let ok = gtk::Button::with_label(label);
        ok.add_css_class("suggested");
        self.buttons.append(&ok);
        ok
    }

    pub fn present(&self) {
        self.window.present();
    }
}

// ------------------------------------------------------------ shared parts

/// The flat, undecorated modal window every dialog uses, and the padded
/// vertical box its content goes in.
fn frame(parent: &impl IsA<gtk::Window>, spacing: i32) -> (gtk::Window, gtk::Box) {
    let win = gtk::Window::builder().transient_for(parent).destroy_with_parent(true).modal(true).decorated(false).build();
    win.add_css_class("rusty-dialog");
    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(spacing)
        .margin_top(22)
        .margin_bottom(22)
        .margin_start(26)
        .margin_end(26)
        .build();
    win.set_child(Some(&bx));
    (win, bx)
}

fn title_label(text: &str) -> gtk::Label {
    let t = gtk::Label::builder().label(text).xalign(0.0).build();
    t.add_css_class("dialog-title");
    t
}

fn body_label(text: &str) -> gtk::Label {
    let b = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    b.add_css_class("dialog-body");
    b
}

/// The right-aligned row of buttons at the bottom.
fn button_row() -> gtk::Box {
    gtk::Box::builder().spacing(8).halign(gtk::Align::End).margin_top(8).build()
}

/// Run `f` when Escape is pressed anywhere in `win`.
fn on_escape(win: &gtk::Window, f: impl Fn() + 'static) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            f();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(keys);
}
