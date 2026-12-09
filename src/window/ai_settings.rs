//! The AI Settings dialog: which AI tool to use, its model, and a test; and
//! which search to use, with the download of the built-in one.

use super::Win;
use crate::ai::embed::install;
use crate::ai::{self, cli, placement};
use crate::net::Progress;
use crate::dialog::ScrollDialog;
use crate::settings::{AiSettings, SearchMode};
use crate::shared;

use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

thread_local! {
    /// The running download of the built-in search, if any. It outlives the
    /// dialog, so reopening it shows the same progress.
    static DOWNLOAD: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

impl Win {
    pub(super) fn ai_settings(self: &Rc<Self>) {
        let d = ScrollDialog::new(
            &self.window,
            "AI Settings",
            "Rusty uses the AI tool you already have installed and signed in to. It only asks the AI \
             for suggestions; Rusty shows you every change and makes it itself.",
        );
        d.window.set_default_size(620, 760);
        let dialog = SettingsDialog::build(&d);
        dialog.connect();
        dialog.find_installed();
        dialog.search.connect();
        dialog.search.refresh();
        // The window owns the dialog's state: its widgets' handlers only hold
        // it weakly, so it's freed once the window closes.
        let owner = RefCell::new(Some(dialog));
        d.window.connect_destroy(move |_| drop(owner.take()));
        d.present();
    }
}

/// The dialog's widgets and what it knows so far.
struct SettingsDialog {
    /// Provider ids, one per entry of `provider`: "auto", then one per CLI.
    ids: Vec<String>,
    provider: gtk::DropDown,
    found: gtk::Label,
    model: gtk::Entry,
    models_list: gtk::StringList,
    pick: gtk::DropDown,
    model_hint: gtk::Label,
    test: gtk::Button,
    test_result: gtk::Label,
    /// The CLIs found installed, once the search for them is done.
    installed: RefCell<Vec<cli::Cli>>,
    /// Set while Rusty fills the model fields itself, so that isn't taken as the user's edit.
    filling: Cell<bool>,
    search: Rc<SearchSection>,
}

impl SettingsDialog {
    /// Build the widgets into `d`.
    fn build(d: &ScrollDialog) -> Rc<Self> {
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
        bx.add_css_class("ai-settings");

        bx.append(&gtk::Label::builder().label("AI tool").xalign(0.0).build());
        let ids: Vec<String> = std::iter::once("auto".to_string())
            .chain(cli::Cli::ALL.iter().map(|c| ai::ProviderKind::Cli(*c).id()))
            .collect();
        let labels: Vec<String> = std::iter::once("Automatic (first one found)".to_string())
            .chain(cli::Cli::ALL.iter().map(|c| c.label().to_string()))
            .collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let provider = gtk::DropDown::from_strings(&label_refs);
        let current = shared().settings.borrow().ai.provider.clone();
        provider.set_selected(ids.iter().position(|i| *i == current).unwrap_or(0) as u32);
        bx.append(&provider);

        let found = gtk::Label::builder().xalign(0.0).wrap(true).build();
        found.add_css_class("dialog-body");
        found.set_text("Looking for installed tools…");
        bx.append(&found);

        bx.append(&gtk::Label::builder().label("Model").xalign(0.0).margin_top(6).build());
        let model_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let model = gtk::Entry::builder().hexpand(true).placeholder_text("The tool's default model").build();
        let models_list = gtk::StringList::new(&[]);
        let pick = gtk::DropDown::builder().model(&models_list).enable_search(true).tooltip_text("Models this tool offers").build();
        pick.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
        model_row.append(&model);
        model_row.append(&pick);
        bx.append(&model_row);
        let model_hint = gtk::Label::builder().xalign(0.0).wrap(true).build();
        model_hint.add_css_class("dialog-body");
        bx.append(&model_hint);

        let test_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        test_row.set_margin_top(6);
        let test = gtk::Button::with_label("Test");
        let test_result = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).build();
        test_result.add_css_class("dialog-body");
        test_row.append(&test);
        test_row.append(&test_result);
        bx.append(&test_row);

        let search = SearchSection::build(&bx);
        smart_drop_section(&bx);

        let note = gtk::Label::builder()
            .label(
                "What's sent to the AI tool: for Summarize, Explain and Tidy Up, the folder's file names, types, \
                 sizes and dates plus the first few hundred characters of small text files; for Smart Rename, the \
                 same for the chosen files; for Smart drop, the dropped items' names, types, sizes, dates and text \
                 excerpts, plus the names of your folders and a few names in each; for Search with the AI tool, only your words (the built-in search \
                 sends nothing). Claude Code: on Pro/Max plans these requests use the separate Agent SDK credit, \
                 then API rates.",
            )
            .xalign(0.0)
            .wrap(true)
            .margin_top(10)
            .build();
        note.add_css_class("dialog-body");
        note.add_css_class("ai-note");
        bx.append(&note);
        d.set_content(&bx);

        Rc::new(SettingsDialog {
            ids,
            provider,
            found,
            model,
            models_list,
            pick,
            model_hint,
            test,
            test_result,
            installed: RefCell::new(vec![]),
            filling: Cell::new(false),
            search,
        })
    }

    /// Hook up the widgets. Each handler holds the dialog weakly: a strong
    /// reference from a widget the dialog owns would keep both alive forever.
    fn connect(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.provider.connect_selected_notify(move |dd| {
            let Some(s) = w.upgrade() else { return };
            let id = s.ids[dd.selected() as usize].clone();
            update_ai(|ai| ai.provider = id);
            s.test_result.set_text("");
            s.load_models();
        });
        let w = Rc::downgrade(self);
        self.model.connect_changed(move |e| {
            if let Some(s) = w.upgrade() {
                s.save_model(&e.text());
            }
        });
        let w = Rc::downgrade(self);
        self.pick.connect_selected_item_notify(move |dd| {
            let Some(s) = w.upgrade() else { return };
            if s.filling.get() {
                return;
            }
            if let Some(item) = dd.selected_item().and_downcast::<gtk::StringObject>() {
                s.model.set_text(&item.string());
            }
        });
        let w = Rc::downgrade(self);
        self.test.connect_clicked(move |b| {
            if let Some(s) = w.upgrade() {
                s.run_test(b);
            }
        });
    }

    /// Which CLI is picked ("auto" resolves to the first installed one).
    fn resolved(&self) -> Option<cli::Cli> {
        let id = &self.ids[self.provider.selected() as usize];
        if id == "auto" {
            self.installed.borrow().first().copied()
        } else {
            // An API provider (later) has no CLI to list models for.
            ai::ProviderKind::from_id(id).map(|ai::ProviderKind::Cli(c)| c)
        }
    }

    /// Show the picked CLI's saved model and hint, then list its models off the UI thread.
    fn load_models(self: &Rc<Self>) {
        let Some(c) = self.resolved() else {
            self.model.set_text("");
            self.model.set_sensitive(false);
            self.model_hint.set_text("");
            return;
        };
        self.model.set_sensitive(true);
        let key = ai::ProviderKind::Cli(c).id();
        self.filling.set(true);
        self.model.set_text(shared().settings.borrow().ai.models.get(&key).map(String::as_str).unwrap_or(""));
        self.models_list.splice(0, self.models_list.n_items(), &[]);
        self.pick.set_sensitive(false);
        self.filling.set(false);
        self.model_hint.set_text(match c {
            cli::Cli::OpenCode => "Any model you've set up in OpenCode, as provider/model (e.g. deepseek/deepseek-chat).",
            cli::Cli::Claude => "e.g. sonnet, opus or haiku. Leave empty for Claude Code's default.",
            _ => "Leave empty for the tool's default, or type a model name it accepts.",
        });
        let s = self.clone();
        glib::spawn_future_local(async move {
            let names = gio::spawn_blocking(move || cli::list_models(c)).await.unwrap_or_default();
            s.filling.set(true);
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            s.models_list.splice(0, s.models_list.n_items(), &refs);
            s.pick.set_selected(gtk::INVALID_LIST_POSITION);
            s.pick.set_sensitive(!names.is_empty());
            s.filling.set(false);
        });
    }

    /// Save the model typed (or picked) for the current CLI; empty: its default.
    fn save_model(&self, text: &str) {
        if self.filling.get() {
            return;
        }
        let Some(c) = self.resolved() else { return };
        let key = ai::ProviderKind::Cli(c).id();
        let text = text.trim().to_string();
        update_ai(|ai| {
            if text.is_empty() {
                ai.models.remove(&key);
            } else {
                ai.models.insert(key, text);
            }
        });
    }

    /// Ask the configured provider for a tiny answer and say whether it came.
    fn run_test(&self, b: &gtk::Button) {
        let settings = shared().settings.borrow().ai.clone();
        let p = match ai::provider_from(&settings) {
            Ok(p) => p,
            Err(e) => {
                self.test_result.set_text(&e);
                return;
            }
        };
        self.test_result.set_text(&format!("Asking {}…", p.label()));
        b.set_sensitive(false);
        let (b, test_result) = (b.clone(), self.test_result.clone());
        glib::spawn_future_local(async move {
            let label = p.label();
            let res = gio::spawn_blocking(move || {
                p.ask("This is a connection test. Reply with {\"ok\": true}.", &cli::ping_schema(), &std::sync::atomic::AtomicBool::new(false))
            })
            .await
            .unwrap_or_else(|_| Err("failed".into()));
            b.set_sensitive(true);
            test_result.set_text(&match res {
                Ok(_) => format!("{label} works."),
                Err(e) => e,
            });
        });
    }

    /// Find the installed tools (and their versions) off the UI thread.
    fn find_installed(self: &Rc<Self>) {
        let s = self.clone();
        glib::spawn_future_local(async move {
            let rows = gio::spawn_blocking(|| {
                cli::Cli::ALL
                    .into_iter()
                    .filter_map(|c| c.find().map(|_| (c, cli::version(c).unwrap_or_default())))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            *s.installed.borrow_mut() = rows.iter().map(|(c, _)| *c).collect();
            s.found.set_text(&if rows.is_empty() {
                "None found. Install Claude Code, OpenCode, Codex or Gemini CLI and sign in to it once in a terminal.".to_string()
            } else {
                let list: Vec<String> = rows
                    .iter()
                    .map(|(c, v)| if v.is_empty() { c.label().to_string() } else { format!("{} {}", c.label(), short_version(v)) })
                    .collect();
                format!("Found: {}", list.join(", "))
            });
            s.load_models();
        });
    }
}

/// AI Settings › Search: which search to use, and the built-in model's
/// download.
struct SearchSection {
    mode: gtk::DropDown,
    status: gtk::Label,
    download: gtk::Button,
    remove: gtk::Button,
    cancel: gtk::Button,
    bar: gtk::ProgressBar,
}

/// Search modes, as stored in the settings, in the order of the drop-down.
const SEARCH_MODES: [SearchMode; 3] = [SearchMode::Auto, SearchMode::Builtin, SearchMode::Ai];

impl SearchSection {
    fn build(bx: &gtk::Box) -> Rc<Self> {
        bx.append(&gtk::Label::builder().label("Search").xalign(0.0).margin_top(14).build());
        let mode = gtk::DropDown::from_strings(&["Automatic (built-in once downloaded)", "Built-in (offline)", "The AI tool above"]);
        let current = shared().settings.borrow().ai.search;
        mode.set_selected(SEARCH_MODES.iter().position(|m| *m == current).unwrap_or(0) as u32);
        bx.append(&mode);
        let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
        status.add_css_class("dialog-body");
        bx.append(&status);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let download = gtk::Button::with_label("Download");
        let remove = gtk::Button::with_label("Remove");
        let cancel = gtk::Button::with_label("Cancel");
        let bar = gtk::ProgressBar::builder().hexpand(true).valign(gtk::Align::Center).show_text(true).build();
        row.append(&download);
        row.append(&remove);
        row.append(&bar);
        row.append(&cancel);
        bx.append(&row);
        Rc::new(Self { mode, status, download, remove, cancel, bar })
    }

    fn connect(self: &Rc<Self>) {
        self.mode.connect_selected_notify(|dd| {
            let mode = SEARCH_MODES[(dd.selected() as usize).min(SEARCH_MODES.len() - 1)];
            update_ai(|ai| ai.search = mode);
        });
        let w = Rc::downgrade(self);
        self.download.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                s.start_download();
            }
        });
        let w = Rc::downgrade(self);
        self.remove.connect_clicked(move |_| {
            let Some(s) = w.upgrade() else { return };
            match install::remove() {
                Ok(()) => s.refresh(),
                Err(e) => s.status.set_text(&e),
            }
        });
        self.cancel.connect_clicked(|_| {
            if let Some(p) = DOWNLOAD.with_borrow(|d| d.clone()) {
                p.cancel.store(true, Ordering::Relaxed);
            }
        });
    }

    /// Show what's on disk, or the running download.
    fn refresh(self: &Rc<Self>) {
        let downloading = DOWNLOAD.with_borrow(|d| d.clone());
        let installed = install::installed();
        self.download.set_visible(!installed && downloading.is_none());
        self.remove.set_visible(installed && downloading.is_none());
        self.bar.set_visible(downloading.is_some());
        self.cancel.set_visible(downloading.is_some());
        if downloading.is_some() {
            self.status.set_text("Downloading the built-in search…");
            self.poll();
        } else if installed {
            self.status.set_text(&format!(
                "Downloaded ({} on disk). Finds files by what their names mean, in over 100 languages, with \
                 nothing sent anywhere. The first search of a big folder reads all its names; later ones are quick.",
                glib::format_size(install::disk_usage())
            ));
        } else {
            match install::download_size() {
                Ok(size) => self.status.set_text(&format!(
                    "Not downloaded. A one-time download of {}: IBM's Granite Embedding model (Apache-2.0, from Hugging Face) \
                     and Microsoft's ONNX Runtime (MIT, from GitHub). Until then, search uses the AI tool.",
                    glib::format_size(size)
                )),
                Err(e) => {
                    self.status.set_text(&e);
                    self.download.set_visible(false);
                }
            }
        }
    }

    fn start_download(self: &Rc<Self>) {
        if DOWNLOAD.with_borrow(|d| d.is_some()) {
            return;
        }
        let progress = Arc::new(Progress::default());
        DOWNLOAD.set(Some(progress.clone()));
        self.refresh();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || install::install(&progress))
                .await
                .unwrap_or_else(|_| Err(String::from("The download failed")));
            DOWNLOAD.set(None);
            let Some(s) = w.upgrade() else { return };
            s.refresh();
            if let Err(e) = res {
                s.status.set_text(&e);
            }
        });
    }

    /// Update the bar while the download runs and this dialog is open.
    fn poll(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let Some(s) = w.upgrade() else { return glib::ControlFlow::Break };
            let Some(p) = DOWNLOAD.with_borrow(|d| d.clone()) else { return glib::ControlFlow::Break };
            let (done, total) = (p.done.load(Ordering::Relaxed) as u64, p.total.load(Ordering::Relaxed).max(1) as u64);
            s.bar.set_fraction((done as f64 / total as f64).clamp(0.0, 1.0));
            s.bar.set_text(Some(&format!("{} of {}", glib::format_size(done), glib::format_size(total))));
            glib::ControlFlow::Continue
        });
    }
}

/// Change the AI settings and save them.
/// Smart drop's memory of where the user filed things, with a way to forget it.
fn smart_drop_section(bx: &gtk::Box) {
    bx.append(&gtk::Label::builder().label("Smart drop").xalign(0.0).margin_top(14).build());
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).build();
    status.add_css_class("dialog-body");
    let forget = gtk::Button::builder().label("Forget").valign(gtk::Align::Center).build();
    let show = |status: &gtk::Label, forget: &gtk::Button| {
        let n = placement::Memory::load().choices.len();
        forget.set_sensitive(n > 0);
        status.set_text(&match n {
            0 => "Drag files onto the Smart drop corner to have your AI suggest where they belong. \
                  Rusty learns from the choices you confirm."
                .to_string(),
            n => format!("Rusty has learned from {} you confirmed, and shows the AI the latest ones.", super::plural(n, "choice")),
        });
    };
    show(&status, &forget);
    let st = status.downgrade();
    forget.connect_clicked(move |b| {
        let Some(st) = st.upgrade() else { return };
        match placement::Memory::clear() {
            Ok(()) => show(&st, b),
            Err(e) => st.set_text(&format!("Couldn't forget: {e}")),
        }
    });
    row.append(&status);
    row.append(&forget);
    bx.append(&row);
}

fn update_ai(change: impl FnOnce(&mut AiSettings)) {
    let sh = shared();
    change(&mut sh.settings.borrow_mut().ai);
    sh.settings.borrow().save();
}

/// "opencode v2.4.2" -> "2.4.2", "2.1.340 (Claude Code)" -> "2.1.340".
fn short_version(v: &str) -> &str {
    v.split_whitespace()
        .map(|w| w.strip_prefix(['v', 'V']).unwrap_or(w))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .unwrap_or(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_versions() {
        assert_eq!(super::short_version("opencode v2.4.2"), "2.4.2");
        assert_eq!(super::short_version("2.1.340 (Claude Code)"), "2.1.340");
        assert_eq!(super::short_version("codex-cli 0.157.1"), "0.157.1");
    }
}
