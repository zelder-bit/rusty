//! The message banner above the status bar.

use super::Win;

use gtk::{glib, prelude::*};
use std::time::Duration;

impl Win {
    /// A banner that hides itself after a few seconds (longer for an error).
    pub fn show_banner(&self, text: &str, error: bool) {
        self.banner.set_text(text);
        if error {
            self.banner_box.add_css_class("error");
        } else {
            self.banner_box.remove_css_class("error");
        }
        self.banner_revealer.set_reveal_child(true);
        // Only the newest banner's timer may hide it.
        let shown = self.banner_gen.get() + 1;
        self.banner_gen.set(shown);
        let latest = self.banner_gen.clone();
        let rev = self.banner_revealer.downgrade();
        let ms = if error { 5000 } else { 2500 };
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if latest.get() == shown {
                if let Some(r) = rev.upgrade() {
                    r.set_reveal_child(false);
                }
            }
        });
    }

    /// A banner that stays until the next one (or until it's hidden).
    pub fn show_sticky_banner(&self, text: &str) {
        self.banner.set_text(text);
        self.banner_box.remove_css_class("error");
        self.banner_revealer.set_reveal_child(true);
        self.banner_gen.set(self.banner_gen.get() + 1); // cancels older timers
    }

    /// Hide the banner now.
    pub(super) fn hide_banner(&self) {
        self.banner_revealer.set_reveal_child(false);
    }
}
