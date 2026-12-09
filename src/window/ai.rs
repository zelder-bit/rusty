//! AI actions in the window: "Ask AI" about a folder (summarize, explain,
//! tidy up), smart rename and natural-language search. The work itself lives
//! in `crate::ai`; this file is the UI. The AI Settings dialog is in
//! `ai_settings.rs`.

use super::{Select, Win, plural};
use crate::ai::{self, Provider, context, embed, plan, search, words};
use crate::net::Progress;
use crate::settings::SearchMode;
use crate::dialog::{self, DialogSpec, ScrollDialog};
use crate::fileops;
use crate::markdown;
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    /// The running AI request or search, if any: one at a time, app-wide.
    /// The banner's Stop button cancels it.
    static RUNNING: RefCell<Option<Arc<Progress>>> = const { RefCell::new(None) };
}

/// What an "Ask AI" menu entry asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Summarize,
    Explain,
    Tidy,
}

impl Ask {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "summarize" => Some(Ask::Summarize),
            "explain" => Some(Ask::Explain),
            "tidy" => Some(Ask::Tidy),
            _ => None,
        }
    }
}

/// The "Ask AI" submenu for a folder. `selected`: about the selected folder
/// rather than the one being shown.
pub(super) fn ask_menu(selected: bool, with_folder_entries: bool) -> gio::Menu {
    let m = gio::Menu::new();
    let act = if selected { "win.ai-ask-selected" } else { "win.ai-ask" };
    if with_folder_entries {
        m.append(Some("Summarize Folder"), Some(&format!("{act}::summarize")));
        m.append(Some("Explain Folder"), Some(&format!("{act}::explain")));
        m.append(Some("Tidy Up Folder…"), Some(&format!("{act}::tidy")));
    }
    let more = gio::Menu::new();
    if selected {
        more.append(Some("Smart Rename…"), Some("win.ai-rename"));
        more.append(Some("Find a Home for It…"), Some("win.smart-drop-selected"));
    } else {
        more.append(Some("Smart Rename All Files…"), Some("win.ai-rename-all"));
        more.append(Some("Search with AI…"), Some("win.ai-search"));
    }
    m.append_section(None, &more);
    m
}

impl Win {
    pub(super) fn init_ai(self: &Rc<Self>) {
        self.add_string_act("ai-ask", |s, id| {
            if let Some(a) = Ask::from_id(&id) {
                s.ai_ask(a, s.cur());
            }
        });
        self.add_string_act("ai-ask-selected", |s, id| {
            let target = s.selected_items().into_iter().find(|i| i.is_dir).map(|i| i.location());
            if let (Some(a), Some(f)) = (Ask::from_id(&id), target) {
                s.ai_ask(a, f);
            }
        });
        self.add_act("ai-rename", |s| {
            let names: Vec<String> = s.selected_items().into_iter().map(|i| i.name).collect();
            s.ai_rename(names);
        });
        self.add_act("ai-rename-all", |s| {
            let show_hidden = shared().settings.borrow().show_hidden;
            let names: Vec<String> = (0..s.store.n_items())
                .filter_map(|i| s.store.item(i).as_ref().and_then(super::item_of))
                .filter(|i| !i.is_dir && (show_hidden || !i.hidden))
                .map(|i| i.name)
                .collect();
            s.ai_rename(names);
        });
        self.add_act("ai-search", |s| s.ai_search_prompt(""));
        self.banner_stop.connect_clicked(|b| {
            if let Some(p) = RUNNING.with_borrow(|r| r.clone()) {
                p.cancel.store(true, Ordering::Relaxed);
                b.set_sensitive(false);
            }
        });
        self.add_act("ai-settings", |s| s.ai_settings());

        // An "Ask AI" button in the search bar: search by description.
        if let Some(bar) = self.search.parent().and_downcast::<gtk::Box>() {
            let b = gtk::Button::builder()
                .label("Ask AI")
                .tooltip_text("Search this folder and its subfolders by description, e.g. “PDFs from last week about invoices” (Ctrl+Enter)")
                .valign(gtk::Align::Center)
                .build();
            b.add_css_class("ai-search");
            b.set_action_name(Some("win.ai-search-bar"));
            bar.append(&b);
        }
        self.add_act("ai-search-bar", |s| {
            let text = s.search.text().trim().to_string();
            if text.is_empty() {
                s.ai_search_prompt("");
            } else {
                s.btn_search.set_active(false); // clears the filter
                s.ai_search(text);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let w = self.weak();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            match w.upgrade() {
                Some(s) if enter && mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                    WidgetExt::activate_action(&s.window, "win.ai-search-bar", None).ok();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.search.add_controller(keys);
    }

    /// The local folder an AI action works on, or a banner saying why not.
    fn local_dir(&self, folder: &gio::File) -> Option<PathBuf> {
        let p = folder.path();
        if p.is_none() {
            self.show_banner("AI actions work on local folders only", true);
        }
        p
    }

    /// Run `work` off the UI thread with a sticky banner saying `doing` and a
    /// Stop button, then hand its result to `done` (or show its error). One
    /// job at a time; Stop sets the job's `Progress::cancel`. Once the job
    /// sets `Progress::total`, `describe(done, total)` replaces the banner.
    fn run_busy<T: Send + 'static>(
        self: &Rc<Self>,
        doing: &str,
        describe: Option<fn(usize, usize) -> String>,
        work: impl FnOnce(&Progress) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Win>, T) + 'static,
    ) {
        if RUNNING.with_borrow(|r| r.is_some()) {
            self.show_banner("Rusty is still busy with the last AI request or search", true);
            return;
        }
        let progress = Arc::new(Progress::default());
        RUNNING.set(Some(progress.clone()));
        self.show_sticky_banner(doing);
        self.banner_stop.set_visible(true);
        // Long jobs say how far along they are.
        let w = self.weak();
        let p = progress.clone();
        let ticker = glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
            let Some(s) = w.upgrade() else { return glib::ControlFlow::Break };
            let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
            if let Some(describe) = describe.filter(|_| total > 0 && !p.cancelled()) {
                s.show_sticky_banner(&describe(done, total));
            }
            glib::ControlFlow::Continue
        });
        let w = self.weak();
        glib::spawn_future_local(async move {
            let job = progress.clone();
            let res = gio::spawn_blocking(move || work(&job)).await.unwrap_or_else(|_| Err(String::from("The request failed")));
            ticker.remove();
            RUNNING.set(None);
            let Some(s) = w.upgrade() else { return };
            s.banner_stop.set_visible(false);
            s.banner_stop.set_sensitive(true);
            match res {
                Ok(v) => {
                    s.hide_banner();
                    done(&s, v);
                }
                Err(e) => s.show_banner(&e, true),
            }
        });
    }

    /// The AI tool from the settings, or a banner saying why there's none.
    /// Looks for programs on disk, so it's quick but not free.
    fn provider(&self) -> Option<Box<dyn Provider>> {
        let settings = shared().settings.borrow().ai.clone();
        ai::provider_from(&settings).map_err(|e| self.show_banner(&e, true)).ok()
    }

    /// `run_busy` with the AI tool: `work` gets the provider, and the flag
    /// that Stop sets (for `Provider::ask`).
    pub(super) fn ai_run<T: Send + 'static>(
        self: &Rc<Self>,
        doing: &str,
        work: impl FnOnce(&dyn Provider, &AtomicBool) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Win>, T) + 'static,
    ) {
        let Some(provider) = self.provider() else { return };
        let doing = format!("{doing} with {}… this can take a little while", provider.label());
        self.run_busy(&doing, None, move |p| work(&*provider, &p.cancel), done);
    }

    // ------------------------------------------------------------ ask about a folder

    fn ai_ask(self: &Rc<Self>, ask: Ask, folder: gio::File) {
        let Some(dir) = self.local_dir(&folder) else { return };
        let name = fileops::base(&folder);
        match ask {
            Ask::Summarize | Ask::Explain => {
                let q = if ask == Ask::Summarize { plan::Question::Summarize } else { plan::Question::Explain };
                let show_hidden = shared().settings.borrow().show_hidden;
                let fname = name.clone();
                self.ai_run(
                    &format!("Reading “{name}”"),
                    move |p, stop| {
                        let (entries, total) = context::read_folder(&dir, show_hidden)?;
                        let prompt = plan::question_prompt(
                            q,
                            &fname,
                            &context::listing(&entries, total),
                            &context::snippets(&dir, &entries),
                        );
                        ai::ask_typed::<plan::Answer>(p, &prompt, &plan::answer_schema(), stop)
                    },
                    move |s, a| s.show_answer(&format!("{} of “{name}”", q.title()), &a.answer),
                );
            }
            Ask::Tidy => {
                let w = self.weak();
                dialog::show(
                    &self.window,
                    DialogSpec {
                        title: &format!("Tidy up “{name}”"),
                        body: Some(
                            "Rusty will ask your AI for a plan and show it to you before anything moves. \
                             Optionally say how you'd like it organized:",
                        ),
                        entry_text: Some(""),
                        ok_label: "Ask AI",
                        ..Default::default()
                    },
                    move |wish| {
                        if let Some(s) = w.upgrade() {
                            s.ai_tidy(dir, name, wish);
                        }
                    },
                );
            }
        }
    }

    fn ai_tidy(self: &Rc<Self>, dir: PathBuf, name: String, wish: String) {
        let show_hidden = shared().settings.borrow().show_hidden;
        let fname = name.clone();
        let dir2 = dir.clone();
        self.ai_run(
            &format!("Planning how to tidy “{name}”"),
            move |p, stop| {
                let (entries, total) = context::read_folder(&dir2, show_hidden)?;
                let prompt = plan::tidy_prompt(&fname, &context::listing(&entries, total), &context::snippets(&dir2, &entries), &wish);
                let reply = ai::ask_typed::<plan::TidyReply>(p, &prompt, &plan::tidy_schema(), stop)?;
                let summary = reply.summary.clone();
                Ok((summary, plan::check_moves(reply, &entries)))
            },
            move |s, (summary, moves)| s.preview_moves(dir, &name, &summary, moves),
        );
    }

    fn preview_moves(self: &Rc<Self>, dir: PathBuf, name: &str, summary: &str, moves: Vec<plan::Move>) {
        if moves.is_empty() {
            let body = if summary.trim().is_empty() { "The AI didn't suggest any moves." } else { summary };
            self.show_answer(&format!("“{name}” looks tidy"), body);
            return;
        }
        let d = ScrollDialog::new(&self.window, &format!("Tidy up “{name}”"), summary);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let mut checks = vec![];
        for m in &moves {
            let label = format!("{}  →  {}/{}", m.file, m.folder, if m.new_folder { "  (new folder)" } else { "" });
            let (row, check) = plan_row(&label, &m.reason, None);
            list.append(&row);
            checks.push(check);
        }
        d.set_content(&list);
        let ok = d.add_ok(&format!("Move {}", plural(moves.len(), "item")));
        update_count(&ok, &checks, "Move", "item");
        let w = self.weak();
        let win = d.window.downgrade();
        let checks: Vec<_> = checks.iter().map(|c| c.downgrade()).collect();
        ok.connect_clicked(move |_| {
            let chosen: Vec<plan::Move> = moves
                .iter()
                .zip(&checks)
                .filter(|(_, c)| c.upgrade().is_some_and(|c| c.is_active()))
                .map(|(m, _)| m.clone())
                .collect();
            if let Some(win) = win.upgrade() {
                win.destroy();
            }
            let Some(s) = w.upgrade() else { return };
            if chosen.is_empty() {
                return;
            }
            let dir = dir.clone();
            let msg = format!("Moved {}", plural(chosen.len(), "item"));
            s.run_op(move || plan::apply_moves(&dir, &chosen), msg, Select::Keep);
        });
        d.present();
    }

    // ------------------------------------------------------------ smart rename

    fn ai_rename(self: &Rc<Self>, names: Vec<String>) {
        if names.is_empty() || self.in_trash() {
            return;
        }
        let Some(dir) = self.local_dir(&self.cur()) else { return };
        let w = self.weak();
        let what = match names.as_slice() {
            [one] => format!("“{one}”"),
            many => plural(many.len(), "item"),
        };
        dialog::show(
            &self.window,
            DialogSpec {
                title: &format!("Smart rename {what}"),
                body: Some(
                    "Rusty will ask your AI for new names and show them to you first. Optionally say \
                     how they should be named (e.g. “date first, then what's in it”):",
                ),
                entry_text: Some(""),
                ok_label: "Ask AI",
                ..Default::default()
            },
            move |wish| {
                if let Some(s) = w.upgrade() {
                    s.ai_rename_ask(dir, names, wish);
                }
            },
        );
    }

    fn ai_rename_ask(self: &Rc<Self>, dir: PathBuf, names: Vec<String>, wish: String) {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let n = names.len();
        let dir2 = dir.clone();
        self.ai_run(
            &format!("Finding names for {}", plural(n, "item")),
            move |p, stop| {
                let existing = existing_names(&dir2);
                let entries: Vec<context::Entry> =
                    names.iter().take(context::MAX_ENTRIES).filter_map(|n| context::Entry::read(&dir2.join(n))).collect();
                let prompt = plan::rename_prompt(&folder, &context::listing(&entries, names.len()), &context::snippets(&dir2, &entries), &wish);
                let reply = ai::ask_typed::<plan::RenameReply>(p, &prompt, &plan::rename_schema(), stop)?;
                let files: std::collections::HashSet<String> = entries.iter().filter(|e| !e.is_dir).map(|e| e.name.clone()).collect();
                Ok((plan::check_renames(reply, &names, &existing, &files), names, existing))
            },
            move |s, (renames, names, existing)| s.preview_renames(dir, renames, names, existing),
        );
    }

    fn preview_renames(self: &Rc<Self>, dir: PathBuf, renames: Vec<plan::Rename>, names: Vec<String>, existing: Vec<String>) {
        if renames.is_empty() {
            self.show_banner("The AI didn't suggest any new names", false);
            return;
        }
        let d = ScrollDialog::new(&self.window, "Smart rename", "Untick any you want to keep, or edit a new name.");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let mut rows = vec![];
        for r in &renames {
            let entry = gtk::Entry::builder().text(&r.to).hexpand(true).build();
            let (row, check) = plan_row(&r.from, &r.reason, Some(&entry));
            list.append(&row);
            rows.push((check, entry));
        }
        d.set_content(&list);
        let ok = d.add_ok(&format!("Rename {}", plural(renames.len(), "item")));
        let checks: Vec<gtk::CheckButton> = rows.iter().map(|(c, _)| c.clone()).collect();
        update_count(&ok, &checks, "Rename", "item");
        let w = self.weak();
        let win = d.window.downgrade();
        let rows: Vec<_> = rows.iter().map(|(c, e)| (c.downgrade(), e.downgrade())).collect();
        ok.connect_clicked(move |_| {
            // Edited names go through the same checks as the AI's.
            let reply = plan::RenameReply {
                renames: renames
                    .iter()
                    .zip(&rows)
                    .filter_map(|(r, (c, e))| Some((r, c.upgrade()?, e.upgrade()?)))
                    .filter(|(_, c, _)| c.is_active())
                    .map(|(r, _, e)| plan::RenameProposal { from: r.from.clone(), to: e.text().to_string(), reason: String::new() })
                    .collect(),
            };
            let wanted = reply.renames.len();
            let chosen = plan::check_renames(reply, &names, &existing, &Default::default());
            let Some(s) = w.upgrade() else { return };
            if chosen.len() < wanted {
                s.show_banner("Some new names clash or aren't valid file names; fix or untick them", true);
                return;
            }
            if let Some(win) = win.upgrade() {
                win.destroy();
            }
            if chosen.is_empty() {
                return;
            }
            let select: std::collections::HashSet<String> = chosen.iter().map(|r| r.to.clone()).collect();
            let dir = dir.clone();
            let msg = format!("Renamed {}", plural(chosen.len(), "item"));
            s.run_op(move || plan::apply_renames(&dir, &chosen), msg, Select::Names(select));
        });
        d.present();
    }

    // ------------------------------------------------------------ search

    fn ai_search_prompt(self: &Rc<Self>, text: &str) {
        let w = self.weak();
        dialog::show(
            &self.window,
            DialogSpec {
                title: "Search with AI",
                body: Some(if builtin_search() {
                    "Describe what you're looking for in this folder and its subfolders, e.g. \
                     “PDFs from last week about invoices”. The built-in search runs on this computer: nothing is sent anywhere."
                } else {
                    "Describe what you're looking for in this folder and its subfolders, e.g. \
                     “PDFs from last week about invoices”. Only your words are sent to the AI, not your file list."
                }),
                entry_text: Some(text),
                ok_label: "Search",
                ..Default::default()
            },
            move |q| {
                if let Some(s) = w.upgrade() {
                    if !q.trim().is_empty() {
                        s.ai_search(q.trim().to_string());
                    }
                }
            },
        );
    }

    /// Search `request` under the current folder, with the built-in model or
    /// the AI tool (see `builtin_search`).
    fn ai_search(self: &Rc<Self>, request: String) {
        let folder = self.cur();
        let Some(dir) = self.local_dir(&folder) else { return };
        if builtin_search() {
            let Ok(now) = glib::DateTime::now_local() else { return };
            let parsed = words::parse(&request, &now);
            if !parsed.topic.is_empty() && !embed::installed() {
                self.show_banner("The built-in search isn't downloaded yet. Download it in AI Settings.", true);
                return;
            }
            let ranker = search::EmbeddingRanker { filter: parsed.filter, topic: parsed.topic };
            let explanation = parsed.explanation;
            self.search("Searching…", request, dir, move |_| Ok((Box::new(ranker) as Box<dyn search::Ranker>, explanation)));
        } else {
            let Some(provider) = self.provider() else { return };
            let name = fileops::base(&folder);
            let req = request.clone();
            let doing = format!("Searching with {}… this can take a little while", provider.label());
            self.search(&doing, request, dir, move |progress| {
                let prompt = search::query_prompt(&req, &name, &context::today());
                let query = ai::ask_typed::<search::Query>(&*provider, &prompt, &search::query_schema(), &progress.cancel)?;
                Ok((Box::new(search::FilterRanker::new(&query)) as Box<dyn search::Ranker>, query.explanation))
            });
        }
    }

    /// The one search body: `plan` picks the ranker (and says what it looks
    /// for), then the folder is walked and ranked off the UI thread.
    fn search(
        self: &Rc<Self>,
        doing: &str,
        request: String,
        dir: PathBuf,
        plan: impl FnOnce(&Progress) -> Result<(Box<dyn search::Ranker>, String), String> + Send + 'static,
    ) {
        let show_hidden = shared().settings.borrow().show_hidden;
        let root = dir.clone();
        self.run_busy(
            doing,
            Some(|done, total| format!("Reading file names for the search: {done} of {total}. Only the first search of a folder does this.")),
            move |progress| {
                let (ranker, explanation) = plan(progress)?;
                let (candidates, partial) = search::walk(&root, show_hidden);
                Ok((explanation, ranker.rank(candidates, progress)?, partial))
            },
            move |s, (explanation, hits, partial)| s.show_hits(&request, &explanation, &dir, hits, partial),
        );
    }

    fn show_hits(self: &Rc<Self>, request: &str, explanation: &str, root: &Path, hits: Vec<search::Hit>, partial: bool) {
        let mut sub = if explanation.trim().is_empty() { format!("“{request}”") } else { explanation.trim().to_string() };
        sub.push_str(&format!(" · {}", plural(hits.len(), "result")));
        if hits.len() >= search::MAX_HITS {
            sub.push_str(" (showing the first ones)");
        }
        if partial {
            sub.push_str(" · the folder is very large, so not everything was searched");
        }
        let d = ScrollDialog::new(&self.window, "Search results", &sub);
        if hits.is_empty() {
            let l = gtk::Label::builder().label("Nothing matched. Try describing it differently.").xalign(0.0).build();
            l.add_css_class("dialog-body");
            d.set_content(&l);
        } else {
            let lb = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).build();
            lb.add_css_class("ai-results");
            for h in &hits {
                lb.append(&hit_row(&h.candidate, root));
            }
            let w = self.weak();
            let win = d.window.downgrade();
            let paths: Vec<PathBuf> = hits.iter().map(|h| h.candidate.path.clone()).collect();
            lb.connect_row_activated(move |_, row| {
                let Some(path) = paths.get(row.index() as usize) else { return };
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return };
                let Some(s) = w.upgrade() else { return };
                if let Some(win) = win.upgrade() {
                    win.destroy();
                }
                s.navigate(gio::File::for_path(parent), true, Select::one(name.to_string_lossy()));
                s.focus_view();
            });
            d.set_content(&lb);
        }
        d.present();
    }

    // ------------------------------------------------------------ answers

    fn show_answer(&self, title: &str, text: &str) {
        let d = ScrollDialog::new(&self.window, title, "");
        let l = gtk::Label::builder().xalign(0.0).yalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).selectable(true).build();
        let markup = markdown::to_pango(text);
        if pango::parse_markup(&markup, '\0').is_ok() {
            l.set_markup(&markup);
        } else {
            l.set_text(text);
        }
        d.set_content(&l);
        let copy = gtk::Button::with_label("Copy");
        let text = text.to_string();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            b.set_label("Copied");
        });
        d.buttons.prepend(&copy);
        d.present();
        // Otherwise the selectable label takes focus and selects everything.
        if let Some(close) = d.buttons.last_child() {
            close.grab_focus();
        }
    }
}

/// Whether searches use the offline model rather than the AI tool.
fn builtin_search() -> bool {
    match shared().settings.borrow().ai.search {
        SearchMode::Builtin => true,
        SearchMode::Ai => false,
        SearchMode::Auto => embed::installed(),
    }
}

/// Every name in `dir` (for clash checks).
fn existing_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// A checkable plan row: the change, an optional editor, and the reason under it.
fn plan_row(text: &str, reason: &str, editor: Option<&gtk::Entry>) -> (gtk::Box, gtk::CheckButton) {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.add_css_class("ai-plan-row");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let check = gtk::CheckButton::builder().active(true).build();
    top.append(&check);
    let l = gtk::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
    if editor.is_some() {
        l.set_width_chars(18);
        l.set_max_width_chars(28);
        top.append(&l);
        top.append(&gtk::Label::new(Some("→")));
    } else {
        l.set_hexpand(true);
        top.append(&l);
    }
    if let Some(e) = editor {
        top.append(e);
        let e = e.clone();
        check.connect_toggled(move |c| e.set_sensitive(c.is_active()));
    }
    row.append(&top);
    if !reason.is_empty() {
        let r = gtk::Label::builder().label(reason).xalign(0.0).wrap(true).margin_start(30).build();
        r.add_css_class("dialog-body");
        r.add_css_class("ai-reason");
        row.append(&r);
    }
    (row, check)
}

/// Keep the OK button's label in step with the ticked rows.
pub(super) fn update_count(ok: &gtk::Button, checks: &[gtk::CheckButton], verb: &'static str, word: &'static str) {
    let all: Rc<Vec<_>> = Rc::new(checks.iter().map(|c| c.downgrade()).collect());
    for c in checks {
        let (ok, all) = (ok.downgrade(), all.clone());
        c.connect_toggled(move |_| {
            let Some(ok) = ok.upgrade() else { return };
            let n = all.iter().filter_map(|c| c.upgrade()).filter(|c| c.is_active()).count();
            ok.set_label(&format!("{verb} {}", plural(n, word)));
            ok.set_sensitive(n > 0);
        });
    }
}

fn hit_row(c: &search::Candidate, root: &Path) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("ai-hit");
    let ctype = fileops::content_type_of(&c.path, c.is_dir);
    let icon = gtk::Image::from_gicon(&gio::content_type_get_symbolic_icon(&ctype));
    row.append(&icon);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    text.append(&gtk::Label::builder().label(&name).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build());
    let folder = c.path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut meta = if folder.is_empty() { "In this folder".to_string() } else { format!("In {folder}") };
    meta.push_str(&format!(" · {}", fileops::human_time(c.mtime)));
    if !c.is_dir {
        meta.push_str(&format!(" · {}", fileops::human_size(c.size)));
    }
    let m = gtk::Label::builder().label(&meta).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
    m.add_css_class("dialog-body");
    text.append(&m);
    row.append(&text);
    row
}

#[cfg(test)]
mod leak_tests {
    use super::*;

    /// Closed dialogs must be freed: an AI dialog with its buttons and rows,
    /// and a small `dialog::show` one. Needs a display (e.g. `xvfb-run cargo
    /// test`); skipped without one. One test, as GTK runs on one thread.
    #[test]
    fn closed_dialogs_are_freed() {
        if gtk::init().is_err() {
            eprintln!("no display; skipping");
            return;
        }
        let parent = gtk::Window::new();
        let d = ScrollDialog::new(&parent, "t", "s");
        let ok = d.add_ok("x");
        let (row, check) = plan_row("a", "b", Some(&gtk::Entry::new()));
        update_count(&ok, std::slice::from_ref(&check), "Move", "item");
        d.set_content(&row);
        let (win, okw, cw) = (d.window.downgrade(), ok.downgrade(), check.downgrade());
        drop((ok, row, check));
        d.present();
        d.window.destroy();
        drop(d);
        for _ in 0..50 {
            glib::MainContext::default().iteration(false);
        }
        assert!(win.upgrade().is_none() && okw.upgrade().is_none() && cw.upgrade().is_none());

        dialog::show(&parent, DialogSpec { title: "t", entry_text: Some("x"), ..Default::default() }, |_| {});
        let small = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.has_css_class("rusty-dialog"))
            .expect("the small dialog is open");
        let weak = small.downgrade();
        small.destroy();
        drop(small);
        for _ in 0..50 {
            glib::MainContext::default().iteration(false);
        }
        assert!(weak.upgrade().is_none(), "a closed dialog::show dialog is freed");
        parent.destroy();
    }
}
