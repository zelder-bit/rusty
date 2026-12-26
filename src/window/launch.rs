//! Running the selected file, asking first if it isn't allowed to run yet.

use super::{Select, Win};
use crate::dialog::{self, DialogSpec};
use crate::fileops::FileItem;
use crate::launch::{self, Runs};

use gtk::{gio, glib};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A program that fails this soon after starting didn't really start.
const STARTING: Duration = Duration::from_secs(10);

impl Win {
    /// What running `it` would mean here, and its path.
    pub(super) fn runnable(&self, it: &FileItem) -> Option<(Runs, PathBuf)> {
        if it.is_dir || self.in_trash() {
            return None;
        }
        Some((launch::runs(&it.name, &it.ctype)?, it.local_path.clone()?))
    }

    /// The selected file, if it can be run.
    pub(super) fn selected_runnable(&self) -> Option<(FileItem, Runs, PathBuf)> {
        let items = self.selected_items();
        let [it] = items.as_slice() else { return None };
        let (kind, path) = self.runnable(it)?;
        Some((it.clone(), kind, path))
    }

    pub(super) fn run_item(self: &Rc<Self>, it: &FileItem, kind: Runs, path: PathBuf) {
        if it.executable {
            self.start(path, kind, false);
            return;
        }
        let body = format!(
            "“{}” isn't allowed to run as a program yet. Programs can read and change your files, so only run it if you trust where it came from.",
            it.display
        );
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec { title: "Run this program?", body: Some(&body), ok_label: "Allow and Run", ..Default::default() },
            move |_| {
                if let Some(s) = w.upgrade() {
                    s.start(path, kind, true);
                }
            },
        );
    }

    fn start(self: &Rc<Self>, path: PathBuf, kind: Runs, allow: bool) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.show_banner(&format!("Starting “{name}”…"), false);
        let w = self.weak();
        glib::spawn_future_local(async move {
            let started = gio::spawn_blocking(move || {
                if allow {
                    launch::allow(&path)?;
                }
                launch::start(&path, kind)
            })
            .await
            .unwrap_or_else(|_| Err(format!("Couldn't run “{name}”")));
            if let (true, Some(s)) = (allow, w.upgrade()) {
                s.load(Select::Keep);
            }
            let child = match started {
                Ok(c) => c,
                Err(e) => {
                    if let Some(s) = w.upgrade() {
                        s.show_banner(&e, true);
                    }
                    return;
                }
            };
            // Waiting also clears the program away once it has ended.
            let since = Instant::now();
            let (_, status) = glib::child_watch_future(glib::Pid(child.id() as i32)).await;
            if let (true, Some(s)) = (status != 0 && since.elapsed() < STARTING, w.upgrade()) {
                s.show_banner(&format!("“{name}” stopped with an error. Right-click › Run in Terminal shows why."), true);
            }
        });
    }

    pub(super) fn act_run_in_terminal(&self) {
        let Some((_, _, path)) = self.selected_runnable() else { return };
        let Some(dir) = path.parent() else { return };
        if let Err(e) = crate::desktop::run_in_terminal(dir, &[path.to_string_lossy().into_owned()]) {
            self.show_banner(&e, true);
        }
    }
}
