//! Context menus and the header-bar menu.

use super::*;
use crate::archive::{self, Format};
use crate::integration;
use crate::launch::Runs;
use crate::settings::SortKey;

const PROPERTIES: (&str, &str) = ("Properties…", "win.properties");

/// A menu section from (label, detailed action) pairs.
fn section(entries: &[(&str, &str)]) -> gio::Menu {
    let s = gio::Menu::new();
    for (label, action) in entries {
        s.append(Some(label), Some(action));
    }
    s
}

pub(super) fn sort_menu() -> gio::Menu {
    let s = gio::Menu::new();
    for key in SortKey::ALL {
        s.append(Some(key.label()), Some(&format!("app.sort::{}", key.id())));
    }
    s.append(Some("Reverse Order"), Some("app.sort-reverse"));
    s
}

pub(super) fn main_menu() -> gio::Menu {
    let m = gio::Menu::new();
    m.append_section(None, &section(&[
        ("New Folder…", "win.new-folder"),
        ("New Window", "win.new-window"),
        ("Open Terminal Here", "win.open-terminal"),
    ]));
    m.append_section(None, &sort_menu());
    m.append_section(None, &section(&[
        ("Show Hidden Files", "app.show-hidden"),
        ("Pin Folder to Pane", "win.bookmark"),
        ("Reload", "win.reload"),
    ]));
    m.append_section(None, &section(&[("Search with AI…", "win.ai-search"), ("AI Settings…", "win.ai-settings")]));
    m.append_section(None, &section(&[
        ("Keyboard Shortcuts", "win.shortcuts"),
        ("Check for Updates…", "win.check-updates"),
        ("Check for Updates Automatically", "app.auto-update-check"),
        ("About Rusty", "app.about"),
    ]));
    m
}

/// Up to 12 apps that can open `ctype`.
fn open_with_menu(ctype: &str) -> Option<gio::Menu> {
    let found = integration::apps_for(ctype);
    let apps = gio::Menu::new();
    for app in found.iter().take(12) {
        let Some(id) = app.id() else { continue };
        let mi = gio::MenuItem::new(Some(&app.display_name()), None);
        mi.set_action_and_target_value(Some("win.open-with"), Some(&id.to_variant()));
        apps.append_item(&mi);
    }
    (!found.is_empty()).then_some(apps)
}

/// "Open Directory In ▸ <editor>" for the installed text and code editors,
/// each item running `action` with the editor's app id.
fn editors_menu(action: &str) -> Option<gio::Menu> {
    let editors = integration::folder_editors();
    let apps = gio::Menu::new();
    for app in &editors {
        let Some(id) = app.id() else { continue };
        let mi = gio::MenuItem::new(Some(&app.display_name()), None);
        mi.set_action_and_target_value(Some(action), Some(&id.to_variant()));
        apps.append_item(&mi);
    }
    (!editors.is_empty()).then_some(apps)
}

impl Win {
    pub(super) fn item_menu(&self) -> gio::Menu {
        let items = self.selected_items();
        let m = gio::Menu::new();
        if self.pick.is_some() {
            m.append(Some("Copy Path"), Some("win.copy-path"));
            if matches!(items.as_slice(), [one] if one.is_dir) {
                m.append(Some("Pin to Pane"), Some("win.bookmark-selected"));
            }
            return m;
        }
        if self.in_trash() {
            m.append_section(None, &section(&[("Restore", "win.restore"), ("Delete Permanently…", "win.delete")]));
            m.append_section(None, &section(&[PROPERTIES]));
            return m;
        }
        let single = (items.len() == 1).then(|| &items[0]);
        let single_dir = single.is_some_and(|i| i.is_dir);

        // Opening a program runs it. A script opens as text, and only offers
        // to run once it's allowed to (Properties, or Run on a program, does that).
        let open = match single.and_then(|i| Some((self.runnable(i)?.0, i.executable))) {
            Some((Runs::Script, true)) => section(&[("Open", "win.open"), ("Run", "win.run"), ("Run in Terminal", "win.run-in-terminal")]),
            Some((Runs::AppImage | Runs::Program, true)) => section(&[("Run", "win.run"), ("Run in Terminal", "win.run-in-terminal")]),
            Some((Runs::AppImage | Runs::Program, false)) => section(&[("Run…", "win.run")]),
            _ => section(&[("Open", "win.open")]),
        };
        if let Some(it) = single {
            if it.is_dir {
                open.append(Some("Open in New Window"), Some("win.open-new-window"));
            }
            let ctype = if it.is_dir { "inode/directory" } else { it.ctype.as_str() };
            if let Some(apps) = open_with_menu(ctype) {
                open.append_submenu(Some("Open With"), &apps);
            }
        }
        m.append_section(None, &open);

        let edit = section(&[("Cut", "win.cut"), ("Copy", "win.copy")]);
        if single_dir {
            edit.append(Some("Paste Into Folder"), Some("win.paste-into"));
        }
        edit.append(Some("Copy Path"), Some("win.copy-path"));
        if single.is_some() {
            edit.append(Some("Rename…"), Some("win.rename"));
        }
        if items.iter().all(|i| i.local_path.is_some()) {
            edit.append(Some("Create Link"), Some("win.create-link"));
        }
        m.append_section(None, &edit);

        if single_dir {
            let here = section(&[
                ("Pin to Pane", "win.bookmark-selected"),
                ("Open Terminal Here", "win.open-terminal-selected"),
            ]);
            if single.is_some_and(|i| i.local_path.is_some()) {
                if let Some(editors) = editors_menu("win.open-selected-dir-in") {
                    here.append_submenu(Some("Open Directory In"), &editors);
                }
            }
            m.append_section(None, &here);
        }

        if items.iter().all(|i| i.local_path.is_some()) && !items.is_empty() {
            let formats = gio::Menu::new();
            for f in Format::ALL {
                formats.append(Some(f.label()), Some(&format!("win.compress::{}", f.id())));
            }
            let arch = gio::Menu::new();
            arch.append_submenu(Some("Compress"), &formats);
            if items.iter().any(|i| !i.is_dir && archive::can_extract(&i.name)) {
                arch.append(Some("Extract Here"), Some("win.extract"));
                arch.append(Some("Extract To…"), Some("win.extract-to"));
            }
            arch.append_submenu(Some("Ask AI"), &super::ai::ask_menu(true, single_dir));
            m.append_section(None, &arch);
        }

        m.append_section(None, &section(&[("Move to Trash", "win.trash"), ("Delete Permanently…", "win.delete")]));
        m.append_section(None, &section(&[PROPERTIES]));
        m
    }

    pub(super) fn background_menu(&self) -> gio::Menu {
        let m = gio::Menu::new();
        if self.pick.is_some() {
            m.append_section(None, &section(&[("New Folder…", "win.new-folder")]));
            m.append_section(None, &sort_menu());
            m.append_section(None, &section(&[("Show Hidden Files", "app.show-hidden"), ("Pin Folder to Pane", "win.bookmark")]));
            return m;
        }
        if self.in_trash() {
            m.append_section(None, &section(&[("Empty Trash…", "win.empty-trash")]));
            return m;
        }
        let here = section(&[
            ("New Folder…", "win.new-folder"),
            ("New File…", "win.new-file"),
            ("Paste", "win.paste"),
            ("Open Terminal Here", "win.open-terminal"),
        ]);
        if self.cur().path().is_some() {
            if let Some(editors) = editors_menu("win.open-dir-in") {
                here.append_submenu(Some("Open Directory In"), &editors);
            }
        }
        m.append_section(None, &here);
        m.append_section(None, &sort_menu());
        m.append_section(None, &section(&[
            ("Select All", "win.select-all"),
            ("Show Hidden Files", "app.show-hidden"),
            ("Pin Folder to Pane", "win.bookmark"),
        ]));
        if self.cur().path().is_some() {
            let ai = gio::Menu::new();
            ai.append_submenu(Some("Ask AI"), &super::ai::ask_menu(false, true));
            m.append_section(None, &ai);
        }
        m.append_section(None, &section(&[PROPERTIES]));
        m
    }
}
