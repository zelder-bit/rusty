//! Updating Rusty from the window: the daily check, the menu's check, the
//! offer, the install and the restart.

use super::{Win, all_windows};
use crate::dialog::{self, DialogSpec};
use crate::shared;
use crate::updates::{self, Check};

use gtk::{gio, glib, prelude::*};
use std::rc::Rc;

impl Win {
    /// The once-a-day check when Rusty starts, if it's turned on.
    pub fn auto_check_updates(self: &Rc<Self>) {
        let due = {
            let sh = shared();
            let s = sh.settings.borrow();
            s.auto_update_check && updates::now_secs() - s.last_update_check >= updates::AUTO_CHECK_SECS
        };
        if due && updates::installed_at().is_some() {
            self.check_updates(false);
        }
    }

    pub(super) fn act_check_updates(self: &Rc<Self>) {
        self.check_updates(true);
    }

    /// Look for a new release. `manual`: the user asked, so report every
    /// outcome; otherwise (the automatic check) speak up only about a newer one.
    pub fn check_updates(self: &Rc<Self>, manual: bool) {
        if UPDATING.get() {
            if manual {
                self.show_banner("Rusty is already updating…", false);
            }
            return;
        }
        if manual {
            self.show_banner("Checking for updates…", false);
        }
        let w = self.weak();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(updates::check).await.unwrap_or(Check::Failed("The check crashed".into()));
            {
                let sh = shared();
                let mut s = sh.settings.borrow_mut();
                s.last_update_check = updates::now_secs();
                s.save();
            }
            let Some(s) = w.upgrade() else { return };
            let current = env!("CARGO_PKG_VERSION");
            let (title, body) = match result {
                Check::Newer(rel) => return s.offer_update(rel),
                _ if !manual => return,
                Check::UpToDate => ("You're up to date".to_string(), format!("Rusty {current} is the latest release.")),
                Check::NoReleases => (
                    "No releases yet".into(),
                    format!("Rusty {current} is installed, and no release has been published on GitHub yet."),
                ),
                Check::Failed(why) => return s.show_banner(&format!("Couldn't check for updates: {why}"), true),
            };
            s.hide_banner();
            dialog::show(&s.window, DialogSpec { title: &title, body: Some(&body), show_cancel: false, ..Default::default() }, |_| {});
        });
    }

    fn offer_update(self: &Rc<Self>, rel: updates::Release) {
        self.hide_banner();
        let current = env!("CARGO_PKG_VERSION");
        let how = if rel.binary.is_some() {
            "Rusty will download it and install it over this copy."
        } else {
            "Rusty will download the source and build it, which can take a few minutes."
        };
        let body = format!("You have {current}. {how}\n\nWhat's new is listed on the release page:\n{}", rel.page);
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: &format!("Rusty {} is available", rel.version),
                body: Some(&body),
                ok_label: "Update Now",
                ..Default::default()
            },
            move |_| {
                if let Some(s) = w.upgrade() {
                    s.install_update(rel);
                }
            },
        );
    }

    fn install_update(self: &Rc<Self>, rel: updates::Release) {
        if UPDATING.replace(true) {
            return;
        }
        let verb = if rel.binary.is_some() { "Downloading" } else { "Downloading and building" };
        self.show_sticky_banner(&format!("{verb} Rusty {}…", rel.version));
        let w = self.weak();
        glib::spawn_future_local(async move {
            let version = rel.version.clone();
            let result = gio::spawn_blocking(move || updates::install(&rel))
                .await
                .unwrap_or_else(|_| Err("The update crashed".into()));
            UPDATING.set(false);
            let Some(s) = w.upgrade() else { return };
            let exe = match result {
                Ok(exe) => exe,
                Err(why) => {
                    s.hide_banner();
                    let body = format!("{why}\n\nYou can also get it from {}", updates::RELEASES_URL);
                    dialog::show(
                        &s.window,
                        DialogSpec { title: "Couldn't update Rusty", body: Some(&body), show_cancel: false, ..Default::default() },
                        |_| {},
                    );
                    return;
                }
            };
            s.hide_banner();
            let app = s.window.application();
            dialog::show(
                &s.window,
                DialogSpec {
                    title: &format!("Rusty {version} is installed"),
                    body: Some("Restart Rusty to start using it. Your windows reopen at the same folders."),
                    ok_label: "Restart Now",
                    ..Default::default()
                },
                move |_| {
                    // Once this click is over: closing the window here frees it
                    // while GTK still needs it to finish off the dialog.
                    if let Some(app) = app {
                        glib::idle_add_local_once(move || restart(&app, &exe));
                    }
                },
            );
        });
    }
}

thread_local! {
    /// An update is downloading or installing.
    static UPDATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Quit, then start the (new) binary again with every window's folder.
/// The relaunch waits for this process to exit, so it becomes the new
/// primary instance instead of handing its folders back to us.
fn restart(app: &gtk::Application, exe: &std::path::Path) {
    let uris: Vec<String> = all_windows().iter().filter(|w| w.pick.is_none()).map(|w| w.cur.borrow().uri().to_string()).collect();
    let script = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; shift; exec \"$@\"";
    let spawned = std::process::Command::new("sh")
        .args(["-c", script, "rusty-restart", &std::process::id().to_string()])
        .arg(exe)
        .args(&uris)
        .spawn();
    if spawned.is_ok() {
        // Not the "quit" action, which only closes a picker if one is in front.
        for w in app.windows() {
            w.close();
        }
        // A `--daemon` instance stays up without windows; this one must exit.
        app.quit();
    }
}
