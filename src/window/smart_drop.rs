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
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// What the AI said about the dropped items, ready for the preview.
struct Suggestions {
    items: Vec<PathBuf>,
    /// What each item is, e.g. "PDF document" (for the memory).
    kinds: Vec<String>,
    picks: Vec<Option<placement::Placement>>,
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
        .transition_duration(120)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .margin_end(22)
        .margin_bottom(44)
        .build()
}

impl Win {
    pub(super) fn init_smart_drop(self: &Rc<Self>) {
        // Show the zone while a drag is over the window.
        let motion = gtk::DropControllerMotion::new();
        let w = self.weak();
        motion.connect_enter(move |_, _, _| {
            if let Some(s) = w.upgrade() {
                s.smart_zone.set_reveal_child(true);
            }
        });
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
                let kinds = items
                    .iter()
                    .map(|i| {
                        let e = entries.iter().find(|e| i.file_name().is_some_and(|n| n.to_string_lossy() == e.name));
                        e.map(|e| fileops::describe_type(&e.ctype, e.is_dir)).unwrap_or_default()
                    })
                    .collect();
                let prompt = placement::prompt(&entries, &excerpts(&items), &folders, &memory.prompt_block(&home), &home);
                let reply = ai::ask_typed::<placement::Reply>(p, &prompt, &placement::schema(), stop)?;
                let picks = placement::check(reply, &items, &home);
                Ok(Suggestions { items, kinds, picks, folders, learned: memory.choices.len() })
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
        let mut rows = vec![];
        for ((item, pick), kind) in sug.items.iter().zip(&sug.picks).zip(&sug.kinds) {
            let row = PickRow::new(item, kind, pick.as_ref(), &sug.folders, &home);
            list.append(&row.widget);
            rows.push(row);
        }
        d.set_content(&list);
        let checks: Vec<gtk::CheckButton> = rows.iter().map(|r| r.check.clone()).collect();
        let ticked = checks.iter().filter(|c| c.is_active()).count();
        let ok = d.add_ok(&format!("Move {}", plural(ticked, "item")));
        ok.set_sensitive(ticked > 0);
        super::ai::update_count(&ok, &checks, "Move", "item");

        let w = self.weak();
        let win = d.window.downgrade();
        let rows: Vec<WeakPickRow> = rows.iter().map(PickRow::downgrade).collect();
        let (items, kinds) = (sug.items, sug.kinds);
        ok.connect_clicked(move |_| {
            let mut moves = vec![];
            let mut choices = vec![];
            let now = glib::DateTime::now_utc().map(|t| t.to_unix()).unwrap_or(0);
            for ((row, item), kind) in rows.iter().zip(&items).zip(&kinds) {
                let Some((dest, new_folder, suggested)) = row.chosen() else { continue };
                let name = item.file_name().unwrap_or_default().to_string_lossy().into_owned();
                choices.push(placement::Choice { name, kind: kind.clone(), suggested, chosen: dest.clone(), time: now });
                moves.push((item.clone(), dest, new_folder));
            }
            if let Some(win) = win.upgrade() {
                win.destroy();
            }
            let Some(s) = w.upgrade() else { return };
            if moves.is_empty() {
                return;
            }
            let msg = match moves.as_slice() {
                [(item, dest, _)] => format!(
                    "Moved “{}” to {}",
                    item.file_name().unwrap_or_default().to_string_lossy(),
                    placement::label(dest, &glib::home_dir())
                ),
                many => format!("Filed {}", plural(many.len(), "item")),
            };
            s.run_op(
                move || {
                    let mut memory = placement::Memory::load();
                    memory.add(choices);
                    let mut errs: Vec<String> = memory.save().err().map(|e| format!("Couldn't remember these choices: {e}")).into_iter().collect();
                    errs.extend(apply(&moves));
                    errs
                },
                msg,
                Select::Keep,
            );
        });
        d.present();
    }
}

/// The start of the dropped text files (never of secret-looking ones).
fn excerpts(items: &[PathBuf]) -> String {
    items
        .iter()
        .filter(|p| p.is_file())
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            if context::looks_secret(&name) {
                return None;
            }
            let text = context::text_start(p)?;
            (!text.trim().is_empty()).then(|| format!("--- {name} ---\n{}\n", text.trim_end()))
        })
        .take(12)
        .collect()
}

/// Make new folders, then move each item (copy, from another disk).
/// Never overwrites. Returns error messages.
fn apply(moves: &[(PathBuf, PathBuf, bool)]) -> Vec<String> {
    let mut errs = vec![];
    for (item, dest, new_folder) in moves {
        if *new_folder && !dest.is_dir() {
            if let Err(e) = std::fs::create_dir(dest) {
                errs.push(format!("Couldn't create “{}”: {e}", dest.display()));
                continue;
            }
        }
        let same_disk = match (item.symlink_metadata(), dest.metadata()) {
            (Ok(a), Ok(b)) => a.dev() == b.dev(),
            _ => false,
        };
        let uri = gio::File::for_path(item).uri().to_string();
        errs.extend(fileops::paste(vec![uri], gio::File::for_path(dest).uri().to_string(), same_disk));
    }
    errs
}

/// One item in the preview: tick, name, folder list and the reason.
struct PickRow {
    widget: gtk::Box,
    check: gtk::CheckButton,
    folder: gtk::DropDown,
    /// The folder of each entry of `folder`, and whether it's new.
    choices: Rc<Vec<(PathBuf, bool)>>,
    /// The AI's pick, if it had one (always the first entry).
    suggested: Option<PathBuf>,
}

struct WeakPickRow {
    check: glib::WeakRef<gtk::CheckButton>,
    folder: glib::WeakRef<gtk::DropDown>,
    choices: Rc<Vec<(PathBuf, bool)>>,
    suggested: Option<PathBuf>,
}

impl WeakPickRow {
    /// Where the user wants the item (folder, new, the AI's pick), if ticked.
    fn chosen(&self) -> Option<(PathBuf, bool, PathBuf)> {
        let (check, folder) = (self.check.upgrade()?, self.folder.upgrade()?);
        if !check.is_active() {
            return None;
        }
        let (dest, new) = self.choices.get(folder.selected() as usize)?.clone();
        Some((dest, new, self.suggested.clone().unwrap_or_default()))
    }
}

impl PickRow {
    fn new(item: &Path, kind: &str, pick: Option<&placement::Placement>, folders: &[placement::Folder], home: &Path) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.add_css_class("ai-plan-row");
        widget.add_css_class("smart-drop-row");
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let check = gtk::CheckButton::builder().active(pick.is_some()).build();
        top.append(&check);
        let ctype = fileops::content_type_of(item, item.is_dir());
        top.append(&gtk::Image::from_gicon(&gio::content_type_get_symbolic_icon(&ctype)));
        let name = item.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let l = gtk::Label::builder()
            .label(&name)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .width_chars(22)
            .max_width_chars(22)
            .tooltip_text(if kind.is_empty() { name.clone() } else { format!("{name} ({kind})") })
            .build();
        top.append(&l);
        top.append(&gtk::Label::new(Some("→")));

        // The AI's pick first, then every folder it was offered.
        let mut choices: Vec<(PathBuf, bool)> = vec![];
        let mut labels: Vec<String> = vec![];
        if let Some(p) = pick {
            choices.push((p.folder.clone(), p.new_folder));
            let new = if p.new_folder { "  (new folder)" } else { "" };
            labels.push(format!("{}{new}", placement::label(&p.folder, home)));
        }
        let here = item.parent().map(Path::to_path_buf);
        for f in folders {
            if pick.is_some_and(|p| p.folder == f.path) {
                continue;
            }
            choices.push((f.path.clone(), false));
            labels.push(placement::label(&f.path, home));
        }
        if choices.is_empty() {
            choices.push((home.to_path_buf(), false));
            labels.push("~".into());
        }
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let folder = gtk::DropDown::from_strings(&refs);
        folder.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
        folder.set_enable_search(true);
        folder.set_hexpand(true);
        folder.set_tooltip_text(Some("Pick another folder (type to search)"));
        top.append(&folder);
        widget.append(&top);

        let reason_text = match pick {
            Some(p) if p.reason.is_empty() => "The AI's pick.".to_string(),
            Some(p) => p.reason.clone(),
            None => "The AI had no usable suggestion for this one. Pick a folder and tick it.".to_string(),
        };
        let reason = gtk::Label::builder().label(&reason_text).xalign(0.0).wrap(true).margin_start(30).build();
        reason.add_css_class("dialog-body");
        reason.add_css_class("ai-reason");
        widget.append(&reason);

        // Correcting the pick: say it'll be remembered, and tick the row.
        let suggested = pick.map(|p| p.folder.clone());
        let choices = Rc::new(choices);
        let (c, chk) = (choices.clone(), check.downgrade());
        let had_pick = pick.is_some();
        folder.connect_selected_notify(move |dd| {
            let Some((dest, _)) = c.get(dd.selected() as usize) else { return };
            if let Some(chk) = chk.upgrade() {
                chk.set_active(true);
            }
            if had_pick && dd.selected() == 0 {
                reason.set_text(&reason_text);
            } else if Some(dest) == here.as_ref() {
                reason.set_text("Already in this folder, so it stays where it is.");
            } else {
                reason.set_text("Your pick. Rusty will remember it for items like this.");
            }
        });
        if !had_pick {
            check.set_tooltip_text(Some("Pick a folder first"));
        }
        PickRow { widget, check, folder, choices, suggested }
    }

    fn downgrade(&self) -> WeakPickRow {
        WeakPickRow {
            check: self.check.downgrade(),
            folder: self.folder.downgrade(),
            choices: self.choices.clone(),
            suggested: self.suggested.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_moves_makes_folders_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("rusty-smart-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Docs")).unwrap();
        std::fs::write(dir.join("a.txt"), "new").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        std::fs::write(dir.join("Docs/a.txt"), "old").unwrap();
        let errs = apply(&[(dir.join("a.txt"), dir.join("Docs"), false), (dir.join("b.txt"), dir.join("New"), true)]);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(std::fs::read_to_string(dir.join("Docs/a.txt")).unwrap(), "old");
        assert!(dir.join("New/b.txt").exists() && !dir.join("b.txt").exists() && !dir.join("a.txt").exists());
        let moved: Vec<String> = std::fs::read_dir(dir.join("Docs")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(moved.len(), 2, "{moved:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
