//! Copy, cut, paste and drag-and-drop.
//!
//! The system clipboard carries the same formats Thunar and Nautilus use, so
//! copy/paste works between them; an internal copy is the fallback.

use super::{Select, Win, file_name, plural};
use crate::fileops;
use crate::shared;

use gtk::{gdk, gio, glib, prelude::*};
use std::collections::HashSet;
use std::rc::Rc;

const GNOME_COPIED: &str = "x-special/gnome-copied-files";
const URI_LIST: &str = "text/uri-list";

impl Win {
    pub(super) fn act_clip(&self, cut: bool) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        *shared().clip.borrow_mut() = Some((uris.clone(), cut));
        let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
        let urilist = uris.join("\r\n") + "\r\n";
        let plain: Vec<String> = items.iter().map(|i| i.file().parse_name().to_string()).collect();
        let bytes = |s: String| glib::Bytes::from_owned(s.into_bytes());
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes(GNOME_COPIED, &bytes(gnome)),
            gdk::ContentProvider::for_bytes(URI_LIST, &bytes(urilist)),
            gdk::ContentProvider::for_value(&plain.join("\n").to_value()),
        ]);
        let _ = self.window.clipboard().set_content(Some(&provider));
        self.show_banner(&format!("{} {}", if cut { "Cut" } else { "Copied" }, plural(items.len(), "item")), false);
    }

    pub(super) fn act_paste(self: &Rc<Self>, dest: gio::File) {
        let clip = self.window.clipboard();
        let formats = clip.formats();
        let external = !clip.is_local() && (formats.contain_mime_type(GNOME_COPIED) || formats.contain_mime_type(URI_LIST));
        let w = self.weak();
        glib::spawn_future_local(async move {
            let from_system = if external { read_clipboard(&clip).await } else { None };
            let Some(s) = w.upgrade() else { return };
            let Some((uris, cut)) = from_system.or_else(|| shared().clip.borrow().clone()) else { return };
            s.paste_uris(uris, cut, dest);
        });
    }

    fn paste_uris(self: &Rc<Self>, uris: Vec<String>, cut: bool, dest: gio::File) {
        if uris.is_empty() {
            return;
        }
        if cut {
            *shared().clip.borrow_mut() = None;
        }
        let names: HashSet<String> = uris.iter().filter_map(|u| file_name(&gio::File::for_uri(u))).collect();
        let msg = format!("{} {}", if cut { "Moved" } else { "Pasted" }, plural(uris.len(), "item"));
        let d = dest.uri().to_string();
        self.run_op(move || fileops::paste(uris, d, cut), msg, Select::Names(names));
    }

    /// Files dropped onto `dest`: moved when on the same filesystem (like
    /// Thunar), otherwise copied.
    pub(super) fn drop_files(self: &Rc<Self>, files: Vec<gio::File>, dest: gio::File) -> bool {
        let files: Vec<gio::File> = files.into_iter().filter(|f| !f.equal(&dest)).collect();
        let Some(first) = files.first() else { return false };
        let fs_id = |f: &gio::File| {
            f.query_info("id::filesystem", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                .ok()
                .and_then(|i| i.attribute_string("id::filesystem"))
        };
        let mv = matches!((fs_id(&dest), fs_id(first)), (Some(a), Some(b)) if a == b);
        let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
        let msg = format!("{} {}", if mv { "Moved" } else { "Copied" }, plural(uris.len(), "item"));
        let d = dest.uri().to_string();
        // Only select the results when they land in the folder being shown.
        let select = if dest.equal(&self.cur()) {
            Select::Names(files.iter().filter_map(file_name).collect())
        } else {
            Select::Keep
        };
        self.run_op(move || fileops::paste(uris, d, mv), msg, select);
        true
    }
}

/// Read file URIs (and whether they were cut) from another app's clipboard.
async fn read_clipboard(clip: &gdk::Clipboard) -> Option<(Vec<String>, bool)> {
    let (stream, mime) = clip.read_future(&[GNOME_COPIED, URI_LIST], glib::Priority::DEFAULT).await.ok()?;
    let out = gio::MemoryOutputStream::new_resizable();
    let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
    out.splice_future(&stream, flags, glib::Priority::DEFAULT).await.ok()?;
    let bytes = out.steal_as_bytes();
    Some(parse_clipboard(&String::from_utf8_lossy(&bytes), mime == GNOME_COPIED))
}

fn parse_clipboard(text: &str, gnome: bool) -> (Vec<String>, bool) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
    let mut cut = false;
    if gnome {
        cut = lines.next_if(|l| *l == "cut" || *l == "copy") == Some("cut");
    }
    let uris = lines.filter(|l| !l.starts_with('#')).map(String::from).collect();
    (uris, cut)
}

#[cfg(test)]
mod tests {
    use super::parse_clipboard;

    #[test]
    fn parses_clipboard_formats() {
        let (u, cut) = parse_clipboard("cut\nfile:///a\nfile:///b\n", true);
        assert!(cut);
        assert_eq!(u, ["file:///a", "file:///b"]);
        let (u, cut) = parse_clipboard("# comment\r\nfile:///a\r\n", false);
        assert!(!cut);
        assert_eq!(u, ["file:///a"]);
    }
}
