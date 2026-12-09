//! Smart drop: a small target that appears in the bottom corner of the
//! window while something is being dragged. Items dropped on it go to the
//! AI, which picks the folder each one belongs in and says why; the user
//! confirms or corrects every pick before anything moves, and Rusty
//! remembers those choices for next time (see `crate::ai::placement`).
//!
//! Dropping anywhere else in the window works as before: straight into the
//! folder (or the folder tile) under the pointer.

use super::{Select, Win, plural};
use crate::ai::{self, context, placement};
use crate::dialog::ScrollDialog;
use crate::fileops;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::path::{Path, PathBuf};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A dropped item and what the AI suggests for it.
struct Dropped {
    path: PathBuf,
    /// What it is, e.g. "PDF document".
    kind: String,
    pick: Option<placement::Placement>,
}

/// How often the zone checks that a drag is still going on.
const WATCH_EVERY: Duration = Duration::from_millis(500);
/// A drag that hasn't moved for this long, away from the zone, counts as
/// over (some drags end without GTK saying so).
const QUIET_FOR: Duration = Duration::from_secs(4);

/// What the AI said about the dropped items, ready for the preview.
struct Suggestions {
    items: Vec<Dropped>,
    /// The folders it chose from, also offered for corrections.
    folders: Vec<placement::Folder>,
    /// Choices remembered so far.
    learned: usize,
}

/// The drop zone, hidden until a drag comes over the window. Goes in the
/// main area's overlay, so it floats over the bottom right of the files.
pub(super) fn build_zone() -> gtk::Revealer {
    let zone = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    zone.add_css_class("smart-drop");
    zone.set_tooltip_text(Some("Drop here and your AI suggests where it belongs. You confirm before anything moves."));
    let glyph = gtk::Label::new(Some("✦"));
    glyph.add_css_class("smart-drop-glyph");
    zone.append(&glyph);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label("Smart drop").xalign(0.0).build();
    title.add_css_class("smart-drop-title");
    let hint = gtk::Label::builder().label("AI finds it a home").xalign(0.0).build();
    hint.add_css_class("smart-drop-hint");
    text.append(&title);
    text.append(&hint);
    zone.append(&text);
    gtk::Revealer::builder()
        .child(&zone)
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(400)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .margin_end(22)
        .margin_bottom(44)
        .build()
}

impl Win {
    pub(super) fn init_smart_drop(self: &Rc<Self>) {
        // Show the zone while a drag is over the window. GTK doesn't always
        // say when a drag leaves (a drop elsewhere in the window, or one
        // cancelled with Escape), so a watchdog also fades the zone out once
        // no drag is in progress, or none has moved for a few seconds.
        let motion = gtk::DropControllerMotion::new();
        let last_move = Rc::new(Cell::new(Instant::now()));
        let watchdog: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let show = {
            let (w, last_move, watchdog, motion) = (self.weak(), last_move.clone(), watchdog.clone(), motion.downgrade());
            move || {
                let Some(s) = w.upgrade() else { return };
                last_move.set(Instant::now());
                s.smart_zone.set_reveal_child(true);
                if watchdog.borrow().is_some() {
                    return;
                }
                let (w, last_move, wd, motion) = (s.weak(), last_move.clone(), watchdog.clone(), motion.clone());
                let id = glib::timeout_add_local(WATCH_EVERY, move || {
                    let Some(s) = w.upgrade() else { return glib::ControlFlow::Break };
                    let dragging = motion.upgrade().is_some_and(|m| m.drop().is_some());
                    let on_zone = s.smart_zone.child().is_some_and(|z| z.state_flags().contains(gtk::StateFlags::DROP_ACTIVE));
                    if dragging && (on_zone || last_move.get().elapsed() < QUIET_FOR) {
                        return glib::ControlFlow::Continue;
                    }
                    s.smart_zone.set_reveal_child(false);
                    wd.take();
                    glib::ControlFlow::Break
                });
                watchdog.replace(Some(id));
            }
        };
        let show = Rc::new(show);
        let sh = show.clone();
        motion.connect_enter(move |_, _, _| sh());
        motion.connect_motion(move |_, _, _| show());
        let w = self.weak();
        motion.connect_leave(move |_| {
            if let Some(s) = w.upgrade() {
                s.smart_zone.set_reveal_child(false);
            }
        });
        self.window.add_controller(motion);

        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let w = self.weak();
        target.connect_drop(move |_, value, _, _| {
            let Some(s) = w.upgrade() else { return false };
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            s.smart_zone.set_reveal_child(false);
            let files = list.files();
            // Let the drag finish before asking.
            glib::idle_add_local_once(move || s.smart_drop(files));
            true
        });
        if let Some(zone) = self.smart_zone.child() {
            zone.add_controller(target);
        }

        self.add_act("smart-drop-selected", |s| {
            let files = s.selected_items().iter().map(|i| i.location()).collect();
            s.smart_drop(files);
        });
    }

    /// Ask the AI where `files` belong, then show its picks to confirm.
    fn smart_drop(self: &Rc<Self>, files: Vec<gio::File>) {
        let total = files.len();
        let items: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).filter(|p| p.symlink_metadata().is_ok()).collect();
        if items.is_empty() {
            self.show_banner("Smart drop works with files on this computer", true);
            return;
        }
        if items.len() < total {
            self.show_banner("Some of the dropped items aren't on this computer; Rusty left them out", true);
        }
        let home = glib::home_dir();
        let shown = self.cur().path();
        let what = match items.as_slice() {
            [one] => format!("“{}”", one.file_name().unwrap_or_default().to_string_lossy()),
            many => plural(many.len(), "item"),
        };
        self.ai_run(
            &format!("Finding a home for {what}"),
            move |p, stop| {
                let memory = placement::Memory::load();
                let first: Vec<PathBuf> = shown.into_iter().chain(memory.favourite_folders()).collect();
                // Never into one of the dropped folders.
                let folders: Vec<placement::Folder> =
                    placement::folders(&home, &first).into_iter().filter(|f| !items.iter().any(|i| f.path.starts_with(i))).collect();
                let entries: Vec<context::Entry> = items.iter().filter_map(|i| context::Entry::read(i)).collect();
                let prompt = placement::prompt(&entries, &context::excerpts(items.clone()), &folders, &memory.prompt_block(&home), &home);
                let reply = ai::ask_typed::<placement::Reply>(p, &prompt, &placement::schema(), stop)?;
                let picks = placement::check(reply, &items, &home);
                let items = items
                    .into_iter()
                    .zip(picks)
                    .map(|(path, pick)| {
                        let kind = fileops::describe_type(&fileops::content_type_of(&path, path.is_dir()), path.is_dir());
                        Dropped { path, kind, pick }
                    })
                    .collect();
                Ok(Suggestions { items, folders, learned: memory.choices.len() })
            },
            |s, sug| s.preview_placements(sug),
        );
    }

    /// The AI's pick for each item, each with a folder list to correct it.
    fn preview_placements(self: &Rc<Self>, sug: Suggestions) {
        let home = glib::home_dir();
        let learned = match sug.learned {
            0 => "Change any pick you disagree with: Rusty remembers your choices for next time.".to_string(),
            n => format!(
                "Change any pick you disagree with. Rusty remembers your choices; it has learned from {} so far.",
                plural(n, "earlier choice")
            ),
        };
        let d = ScrollDialog::new(&self.window, "Smart drop", &learned);
        d.window.add_css_class("smart-drop-dialog");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let mut checks = vec![];
        let rows: Vec<PickRow> = sug
            .items
            .into_iter()
            .map(|item| {
                let (widget, check, row) = PickRow::build(item, &sug.folders, &home);
                list.append(&widget);
                checks.push(check);
                row
            })
            .collect();
        d.set_content(&list);
        let ticked = checks.iter().filter(|c| c.is_active()).count();
        let ok = d.add_ok(&format!("Move {}", plural(ticked, "item")));
        ok.set_sensitive(ticked > 0);
        super::ai::update_count(&ok, &checks, "Move", "item");

        let w = self.weak();
        let win = d.window.downgrade();
        ok.connect_clicked(move |_| {
            let now = glib::DateTime::now_utc().map(|t| t.to_unix()).unwrap_or(0);
            let (moves, choices): (Vec<_>, Vec<_>) = rows
                .iter()
                .filter_map(|r| {
                    let to = r.chosen()?;
                    let it = &r.item;
                    let name = it.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let suggested = it.pick.as_ref().map(|p| p.to.folder.clone());
                    let choice = placement::Choice { name, kind: it.kind.clone(), suggested, chosen: to.folder.clone(), time: now };
                    Some(((it.path.clone(), to), choice))
                })
                .unzip();
            if let Some(win) = win.upgrade() {
                win.destroy();
            }
            let Some(s) = w.upgrade() else { return };
            let msg = match moves.as_slice() {
                [] => return,
                [(item, to)] => format!(
                    "Filed “{}” in {}",
                    item.file_name().unwrap_or_default().to_string_lossy(),
                    placement::label(&to.folder, &glib::home_dir())
                ),
                many => format!("Filed {}", plural(many.len(), "item")),
            };
            s.run_op(
                move || {
                    let mut memory = placement::Memory::load();
                    memory.add(choices);
                    let saved = memory.save().err().map(|e| format!("Couldn't remember these choices: {e}"));
                    saved.into_iter().chain(placement::apply(&moves)).collect()
                },
                msg,
                Select::Keep,
            );
        });
        d.present();
    }
}

/// One item in the preview: which folder each entry of its list stands for,
/// and weak handles on the widgets the OK button reads.
struct PickRow {
    item: Dropped,
    /// The folder of each entry of `folder`: the AI's pick first, if any.
    choices: Vec<placement::Destination>,
    check: glib::WeakRef<gtk::CheckButton>,
    folder: glib::WeakRef<gtk::DropDown>,
}

impl PickRow {
    /// The row's widget and tick box, and the row. Ticked only when the AI
    /// had a usable pick; choosing a folder ticks it.
    fn build(item: Dropped, folders: &[placement::Folder], home: &Path) -> (gtk::Box, gtk::CheckButton, PickRow) {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.add_css_class("ai-plan-row");
        widget.add_css_class("smart-drop-row");
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let check = gtk::CheckButton::builder().active(item.pick.is_some()).build();
        top.append(&check);
        let ctype = fileops::content_type_of(&item.path, item.path.is_dir());
        top.append(&gtk::Image::from_gicon(&gio::content_type_get_symbolic_icon(&ctype)));
        let name = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let l = gtk::Label::builder()
            .label(&name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .width_chars(22)
            .max_width_chars(22)
            .tooltip_text(format!("{name} ({})", item.kind))
            .build();
        top.append(&l);
        top.append(&gtk::Label::new(Some("→")));

        // The AI's pick first, then every folder it was offered (or home).
        let pick = item.pick.as_ref().map(|p| p.to.clone());
        let others = folders.iter().map(|f| placement::Destination { folder: f.path.clone(), new: false });
        let mut choices: Vec<placement::Destination> = pick.clone().into_iter().chain(others.filter(|d| Some(d) != pick.as_ref())).collect();
        if choices.is_empty() {
            choices.push(placement::Destination { folder: home.to_path_buf(), new: false });
        }
        let labels: Vec<String> = choices
            .iter()
            .map(|d| format!("{}{}", placement::label(&d.folder, home), if d.new { "  (new folder)" } else { "" }))
            .collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let folder = gtk::DropDown::from_strings(&refs);
        folder.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
        folder.set_enable_search(true);
        folder.set_hexpand(true);
        folder.set_tooltip_text(Some("Pick another folder (type to search)"));
        top.append(&folder);
        widget.append(&top);

        let ai_says = match &item.pick {
            Some(p) if !p.reason.is_empty() => p.reason.clone(),
            Some(_) => "The AI's pick.".to_string(),
            None => "The AI had no usable suggestion for this one. Pick a folder.".to_string(),
        };
        let reason = gtk::Label::builder().label(&ai_says).xalign(0.0).wrap(true).margin_start(30).build();
        reason.add_css_class("dialog-body");
        reason.add_css_class("ai-reason");
        widget.append(&reason);

        // A correction ticks the row and says it'll be remembered.
        let chk = check.downgrade();
        let has_pick = item.pick.is_some();
        folder.connect_selected_notify(move |dd| {
            if let Some(chk) = chk.upgrade() {
                chk.set_active(true);
            }
            let theirs = has_pick && dd.selected() == 0;
            reason.set_text(if theirs { &ai_says } else { "Your pick. Rusty will remember it for items like this." });
        });
        let row = PickRow { item, choices, check: check.downgrade(), folder: folder.downgrade() };
        (widget, check, row)
    }

    /// Where the user wants the item, if its row is ticked.
    fn chosen(&self) -> Option<placement::Destination> {
        let (check, folder) = (self.check.upgrade()?, self.folder.upgrade()?);
        check.is_active().then(|| self.choices.get(folder.selected() as usize).cloned()).flatten()
    }
}
