//! The Personalize popover: accent colour, mode, title bar, icons, default app.

use super::*;
use crate::integration;
use crate::settings::{Accent, Mode};
use crate::style::ACCENTS;

/// A tiny 2x2 tile glyph in the accent colour for the Personalize button.
pub(super) fn glyph() -> gtk::Grid {
    let g = gtk::Grid::builder()
        .row_spacing(2)
        .column_spacing(2)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    for (i, dim) in [false, true, true, false].into_iter().enumerate() {
        let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        d.add_css_class("persona-dot");
        if dim {
            d.add_css_class("alt");
        }
        g.attach(&d, (i % 2) as i32, (i / 2) as i32, 1, 1);
    }
    g
}

impl Win {
    pub(super) fn personalize_popover(&self, weak: &Weak<Win>) -> gtk::Popover {
        let pop = gtk::Popover::new();
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
        bx.add_css_class("settings-box");
        let t = gtk::Label::builder().label("Personalize").xalign(0.0).build();
        t.add_css_class("settings-title");
        bx.append(&t);

        bx.append(&gtk::Label::builder().label("Accent colour").xalign(0.0).build());
        let grid = gtk::Grid::builder().column_spacing(4).row_spacing(4).build();
        let choices = std::iter::once(("Theme", Accent::Theme))
            .chain(ACCENTS.iter().map(|&(name, hex)| (name, Accent::Hex(hex.into()))));
        for (i, (name, accent)) in choices.enumerate() {
            let b = gtk::Button::builder().tooltip_text(name).build();
            b.add_css_class("swatch");
            b.add_css_class(&format!("swatch-{}", name.to_lowercase()));
            self.swatches.borrow_mut().push((b.clone(), accent.clone()));
            b.connect_clicked(move |_| {
                crate::set_accent(accent.clone());
                for w in all_windows() {
                    w.mark_swatches();
                }
            });
            grid.attach(&b, (i % 6) as i32, (i / 6) as i32, 1, 1);
        }
        bx.append(&grid);

        bx.append(&gtk::Label::builder().label("Mode").xalign(0.0).margin_top(6).build());
        // Two rows of three, so the popover stays narrow as modes are added.
        let row = gtk::Grid::builder().column_homogeneous(true).row_homogeneous(true).build();
        let current = shared().settings.borrow().mode;
        let mut group: Option<gtk::ToggleButton> = None;
        for (i, mode) in Mode::ALL.into_iter().enumerate() {
            let t = gtk::ToggleButton::with_label(mode.label());
            t.set_group(group.as_ref());
            group.get_or_insert_with(|| t.clone());
            t.set_active(current == mode);
            t.connect_toggled(move |b| {
                if b.is_active() {
                    crate::set_mode(mode);
                    for w in all_windows() {
                        w.mark_swatches();
                    }
                }
            });
            row.attach(&t, (i % 3) as i32, (i / 3) as i32, 1, 1);
        }
        bx.append(&row);

        let tb = gtk::CheckButton::builder()
            .label("Use the system title bar (new windows)")
            .active(shared().settings.borrow().system_titlebar)
            .margin_top(6)
            .build();
        tb.connect_toggled(|c| {
            let sh = shared();
            sh.settings.borrow_mut().system_titlebar = c.is_active();
            sh.settings.borrow().save();
        });
        bx.append(&tb);

        let colour = gtk::CheckButton::builder()
            .label("Full-colour icons")
            .tooltip_text("Show folders, files and drives in your icon theme's own colours")
            .active(shared().settings.borrow().full_colour_icons)
            .build();
        colour.connect_toggled(|c| {
            let sh = shared();
            // Also reached when the box is set to match another window's, below.
            if c.is_active() == sh.settings.borrow().full_colour_icons {
                return;
            }
            sh.settings.borrow_mut().full_colour_icons = c.is_active();
            sh.settings.borrow().save();
            for w in all_windows() {
                w.redraw_icons();
            }
        });
        bx.append(&colour);

        let dialogs = gtk::CheckButton::builder()
            .label("Use Rusty for other apps' file dialogs")
            .tooltip_text("Choosing a file or a place to save in another app opens Rusty. Apps that draw their own dialogs keep them.")
            .active(integration::has_file_dialogs())
            .build();
        dialogs.connect_toggled(glib::clone!(#[strong] weak, move |c| {
            let on = c.is_active();
            // Also reached when the box is set to match the switch, below.
            if on == integration::has_file_dialogs() {
                return;
            }
            c.set_sensitive(false);
            glib::spawn_future_local(glib::clone!(#[strong] weak, #[strong] c, async move {
                let work = move || integration::set_file_dialogs(on, crate::SERVE_DIALOGS_ACTION);
                let problems = gio::spawn_blocking(work).await.unwrap_or_else(|_| vec!["something went wrong".into()]);
                c.set_sensitive(true);
                c.set_active(integration::has_file_dialogs());
                let Some(s) = weak.upgrade() else { return };
                match problems.first() {
                    Some(p) => s.show_banner(&format!("File dialogs: {p}"), true),
                    None if on => s.show_banner("Other apps now use Rusty's file dialogs", false),
                    None => s.show_banner("Other apps have their usual file dialogs back", false),
                }
            }));
        }));
        bx.append(&dialogs);

        let def = gtk::Button::builder().label("Make Rusty my default file manager").margin_top(10).build();
        def.connect_clicked(glib::clone!(#[strong] weak, move |_| {
            let Some(s) = weak.upgrade() else { return };
            let problems = integration::make_default();
            if problems.is_empty() {
                crate::dbus::serve(&s.app);
                s.show_banner("Rusty is now your default file manager", false);
            } else {
                s.show_banner(&format!("Couldn't fully set default: {}", problems.join("; ")), true);
            }
        }));
        bx.append(&def);
        // GTK closes a popover that is smaller than its content's minimum size,
        // even for the one frame before it grows to fit a mode with larger
        // controls. The scroller's minimum is tiny, so that never happens, and
        // it still asks for the content's full size.
        let scroll = gtk::ScrolledWindow::builder()
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .css_classes(["settings-scroll"])
            .child(&bx)
            .build();
        pop.set_child(Some(&scroll));
        pop.connect_show(glib::clone!(#[strong] weak, move |_| {
            dialogs.set_active(integration::has_file_dialogs());
            colour.set_active(shared().settings.borrow().full_colour_icons);
            if let Some(s) = weak.upgrade() {
                s.mark_swatches();
            }
        }));
        pop
    }

    fn mark_swatches(&self) {
        let sh = shared();
        let (accent, mode) = {
            let s = sh.settings.borrow();
            (s.accent.clone(), s.mode)
        };
        for (b, a) in self.swatches.borrow().iter() {
            if *a == Accent::Theme {
                let tip = if crate::style::theme_accent_follows_system(mode) {
                    "Theme: use the system theme's selection colour".to_string()
                } else {
                    format!("Theme: use {} mode's own accent", mode.label())
                };
                b.set_tooltip_text(Some(&tip));
            }
            if *a == accent {
                b.add_css_class("chosen");
            } else {
                b.remove_css_class("chosen");
            }
        }
    }
}
