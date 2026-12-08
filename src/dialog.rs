//! Small flat modal dialogs (prompt / confirm / info).

use gtk::{gdk, glib, prelude::*};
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

/// Show a dialog; `on_ok` gets the entry text (or empty string) when confirmed.
pub fn show(parent: &impl IsA<gtk::Window>, spec: DialogSpec, on_ok: impl FnOnce(String) + 'static) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .resizable(false)
        .decorated(false)
        .default_width(440)
        .build();
    win.add_css_class("slate-dialog");

    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(22)
        .margin_bottom(22)
        .margin_start(26)
        .margin_end(26)
        .build();
    let title = gtk::Label::builder().label(spec.title).xalign(0.0).build();
    title.add_css_class("dialog-title");
    bx.append(&title);
    if let Some(body) = spec.body {
        let b = gtk::Label::builder().label(body).xalign(0.0).wrap(true).max_width_chars(56).build();
        b.add_css_class("dialog-body");
        bx.append(&b);
    }
    let entry = spec.entry_text.map(|t| {
        let e = gtk::Entry::builder().text(t).build();
        bx.append(&e);
        e
    });

    let row = gtk::Box::builder().spacing(8).halign(gtk::Align::End).margin_top(8).build();
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label(spec.ok_label);
    ok.add_css_class(spec.ok_style);
    if spec.show_cancel {
        row.append(&cancel);
    }
    row.append(&ok);
    bx.append(&row);
    win.set_child(Some(&bx));

    // Give keyboard focus back to whatever had it (e.g. the file view).
    let prev_focus = GtkWindowExt::focus(parent.upcast_ref::<gtk::Window>());
    let cb: Rc<RefCell<Option<Box<dyn FnOnce(String)>>>> = Rc::new(RefCell::new(Some(Box::new(on_ok))));
    let respond = {
        let win = win.clone();
        let entry = entry.clone();
        let cb = cb.clone();
        Rc::new(move |accepted: bool| {
            let text = entry.as_ref().map(|e| e.text().to_string()).unwrap_or_default();
            let f = cb.borrow_mut().take();
            win.destroy();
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
    let keys = gtk::EventControllerKey::new();
    {
        let r = respond.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                r(false);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    win.add_controller(keys);
    win.present();

    match entry {
        Some(e) => {
            e.grab_focus();
            let text = spec.entry_text.unwrap_or_default().to_string();
            if spec.select_stem {
                let mut stem_len = text.chars().count();
                if let Some(i) = text.rfind('.').filter(|&i| i > 0) {
                    let mut stem = &text[..i];
                    if let Some(s) = stem.strip_suffix(".tar") {
                        stem = s;
                    }
                    stem_len = stem.chars().count();
                }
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
