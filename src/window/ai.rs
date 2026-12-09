//! AI actions in the window: "Ask AI" about a folder (summarize, explain,
//! tidy up), smart rename, natural-language search, and the AI Settings
//! dialog. The work itself lives in `crate::ai`; this file is the UI.

use super::{Select, Win, plural};
use crate::ai::{self, Provider, cli, context, plan, search};
use crate::dialog::{self, DialogSpec};
use crate::fileops;
use crate::shared;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

thread_local! {
    /// One AI request at a time, app-wide.
    static BUSY: Cell<bool> = const { Cell::new(false) };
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

    /// Run `work` with the configured provider off the UI thread, with a
    /// banner while it runs, then hand the result to `done`.
    fn ai_run<T: Send + 'static>(
        self: &Rc<Self>,
        doing: &str,
        work: impl FnOnce(&dyn Provider) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&Rc<Win>, T) + 'static,
    ) {
        if BUSY.get() {
            self.show_banner("Rusty is still waiting for the last AI answer", true);
            return;
        }
        let settings = shared().settings.borrow().ai.clone();
        let provider = match ai::provider_from(&settings) {
            Ok(p) => p,
            Err(e) => {
                self.show_banner(&e, true);
                return;
            }
        };
        BUSY.set(true);
        self.show_sticky_banner(&format!("{doing} with {}… this can take a little while", provider.label()));
        let w = self.weak();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || work(&*provider))
                .await
                .unwrap_or_else(|_| Err("The AI request failed".into()));
            BUSY.set(false);
            let Some(s) = w.upgrade() else { return };
            match res {
                Ok(v) => {
                    s.banner_revealer.set_reveal_child(false);
                    done(&s, v);
                }
                Err(e) => s.show_banner(&e, true),
            }
        });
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
                    move |p| {
                        let (entries, total) = context::read_folder(&dir, show_hidden)?;
                        let prompt = plan::question_prompt(
                            q,
                            &fname,
                            &context::listing(&entries, total),
                            &context::snippets(&dir, &entries),
                        );
                        ai::ask_typed::<plan::Answer>(p, &prompt, &plan::answer_schema())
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
            move |p| {
                let (entries, total) = context::read_folder(&dir2, show_hidden)?;
                let prompt = plan::tidy_prompt(&fname, &context::listing(&entries, total), &context::snippets(&dir2, &entries), &wish);
                let reply = ai::ask_typed::<plan::TidyReply>(p, &prompt, &plan::tidy_schema())?;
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
        let d = AiDialog::new(&self.window, &format!("Tidy up “{name}”"), summary);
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
            move |p| {
                let existing = existing_names(&dir2);
                let entries: Vec<context::Entry> =
                    names.iter().take(context::MAX_ENTRIES).filter_map(|n| context::Entry::read(&dir2.join(n))).collect();
                let prompt = plan::rename_prompt(&folder, &context::listing(&entries, names.len()), &context::snippets(&dir2, &entries), &wish);
                let reply = ai::ask_typed::<plan::RenameReply>(p, &prompt, &plan::rename_schema())?;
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
        let d = AiDialog::new(&self.window, "Smart rename", "Untick any you want to keep, or edit a new name.");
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
                body: Some(
                    "Describe what you're looking for in this folder and its subfolders, e.g. \
                     “PDFs from last week about invoices”. Only your words are sent to the AI, not your file list.",
                ),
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

    fn ai_search(self: &Rc<Self>, request: String) {
        let folder = self.cur();
        let Some(dir) = self.local_dir(&folder) else { return };
        let name = fileops::base(&folder);
        let show_hidden = shared().settings.borrow().show_hidden;
        let root = dir.clone();
        let req = request.clone();
        self.ai_run(
            "Searching",
            move |p| {
                let prompt = search::query_prompt(&req, &name, &context::today());
                let query = ai::ask_typed::<search::Query>(p, &prompt, &search::query_schema())?;
                let explanation = query.explanation.clone();
                let ranker: Box<dyn search::Ranker> = Box::new(search::FilterRanker { query });
                let (candidates, partial) = search::walk(&root, show_hidden);
                Ok((explanation, ranker.rank(candidates), partial))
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
        let d = AiDialog::new(&self.window, "Search results", &sub);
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
        let d = AiDialog::new(&self.window, title, "");
        let l = gtk::Label::builder().xalign(0.0).yalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).selectable(true).build();
        let markup = markdown_to_pango(text);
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

    // ------------------------------------------------------------ settings

    fn ai_settings(self: &Rc<Self>) {
        let d = AiDialog::new(
            &self.window,
            "AI Settings",
            "Rusty uses the AI tool you already have installed and signed in to. It only asks the AI \
             for suggestions; Rusty shows you every change and makes it itself.",
        );
        d.window.set_default_size(620, 640);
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

        let note = gtk::Label::builder()
            .label(
                "What's sent: for Summarize, Explain and Tidy Up, the folder's file names, types, sizes and dates \
                 plus the first few hundred characters of small text files; for Smart Rename, the same for the \
                 chosen files; for Search, only your words. Claude Code: on Pro/Max plans these requests use \
                 the separate Agent SDK credit, then API rates.",
            )
            .xalign(0.0)
            .wrap(true)
            .margin_top(10)
            .build();
        note.add_css_class("dialog-body");
        note.add_css_class("ai-note");
        bx.append(&note);
        d.set_content(&bx);

        // Which provider id is picked ("auto" resolves to the first installed one).
        let ids = Rc::new(ids);
        let installed: Rc<RefCell<Vec<cli::Cli>>> = Rc::new(RefCell::new(vec![]));
        let resolved = {
            let ids = ids.clone();
            let installed = installed.clone();
            let provider = provider.downgrade();
            Rc::new(move || -> Option<cli::Cli> {
                let id = &ids[provider.upgrade()?.selected() as usize];
                if id == "auto" {
                    installed.borrow().first().copied()
                } else {
                    // An API provider (later) has no CLI to list models for.
                    ai::ProviderKind::from_id(id).map(|ai::ProviderKind::Cli(c)| c)
                }
            })
        };
        let filling = Rc::new(Cell::new(false));
        let load_models = {
            let (model, pick, model_hint) = (model.downgrade(), pick.downgrade(), model_hint.downgrade());
            let (models_list, filling, resolved) = (models_list.clone(), filling.clone(), resolved.clone());
            Rc::new(move || {
                let (Some(model), Some(pick), Some(model_hint)) = (model.upgrade(), pick.upgrade(), model_hint.upgrade()) else { return };
                let Some(c) = resolved() else {
                    model.set_text("");
                    model.set_sensitive(false);
                    model_hint.set_text("");
                    return;
                };
                model.set_sensitive(true);
                let key = ai::ProviderKind::Cli(c).id();
                filling.set(true);
                model.set_text(shared().settings.borrow().ai.models.get(&key).map(String::as_str).unwrap_or(""));
                models_list.splice(0, models_list.n_items(), &[]);
                pick.set_sensitive(false);
                filling.set(false);
                model_hint.set_text(match c {
                    cli::Cli::OpenCode => "Any model you've set up in OpenCode, as provider/model (e.g. deepseek/deepseek-chat).",
                    cli::Cli::Claude => "e.g. sonnet, opus or haiku. Leave empty for Claude Code's default.",
                    _ => "Leave empty for the tool's default, or type a model name it accepts.",
                });
                let (models_list, pick, filling) = (models_list.clone(), pick.downgrade(), filling.clone());
                glib::spawn_future_local(async move {
                    let names = gio::spawn_blocking(move || cli::list_models(c)).await.unwrap_or_default();
                    let Some(pick) = pick.upgrade() else { return };
                    filling.set(true);
                    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                    models_list.splice(0, models_list.n_items(), &refs);
                    pick.set_selected(gtk::INVALID_LIST_POSITION);
                    pick.set_sensitive(!names.is_empty());
                    filling.set(false);
                });
            })
        };

        {
            let (ids, load_models, test_result) = (ids.clone(), load_models.clone(), test_result.downgrade());
            provider.connect_selected_notify(move |dd| {
                let sh = shared();
                sh.settings.borrow_mut().ai.provider = ids[dd.selected() as usize].clone();
                sh.settings.borrow().save();
                if let Some(t) = test_result.upgrade() {
                    t.set_text("");
                }
                load_models();
            });
        }
        {
            let (resolved, filling) = (resolved.clone(), filling.clone());
            model.connect_changed(move |e| {
                if filling.get() {
                    return;
                }
                let Some(c) = resolved() else { return };
                let sh = shared();
                let key = ai::ProviderKind::Cli(c).id();
                let text = e.text().trim().to_string();
                let mut s = sh.settings.borrow_mut();
                if text.is_empty() {
                    s.ai.models.remove(&key);
                } else {
                    s.ai.models.insert(key, text);
                }
                drop(s);
                sh.settings.borrow().save();
            });
        }
        {
            let (model, filling) = (model.downgrade(), filling.clone());
            pick.connect_selected_item_notify(move |dd| {
                if filling.get() {
                    return;
                }
                let Some(model) = model.upgrade() else { return };
                if let Some(s) = dd.selected_item().and_downcast::<gtk::StringObject>() {
                    model.set_text(&s.string());
                }
            });
        }
        {
            let test_result = test_result.downgrade();
            test.connect_clicked(move |b| {
                let Some(test_result) = test_result.upgrade() else { return };
                let settings = shared().settings.borrow().ai.clone();
                let p = match ai::provider_from(&settings) {
                    Ok(p) => p,
                    Err(e) => {
                        test_result.set_text(&e);
                        return;
                    }
                };
                test_result.set_text(&format!("Asking {}…", p.label()));
                b.set_sensitive(false);
                let (b, test_result) = (b.downgrade(), test_result.downgrade());
                glib::spawn_future_local(async move {
                    let label = p.label();
                    let res = gio::spawn_blocking(move || {
                        p.ask("This is a connection test. Reply with {\"ok\": true}.", &cli::ping_schema())
                    })
                    .await
                    .unwrap_or_else(|_| Err("failed".into()));
                    // The dialog may have been closed while waiting.
                    let (Some(b), Some(test_result)) = (b.upgrade(), test_result.upgrade()) else { return };
                    b.set_sensitive(true);
                    test_result.set_text(&match res {
                        Ok(_) => format!("{label} works."),
                        Err(e) => e,
                    });
                });
            });
        }

        // Find the installed tools (and their versions) off the UI thread.
        {
            let (found, installed, load_models) = (found.downgrade(), installed.clone(), load_models.clone());
            glib::spawn_future_local(async move {
                let rows = gio::spawn_blocking(|| {
                    cli::Cli::ALL
                        .into_iter()
                        .filter_map(|c| c.find().map(|_| (c, cli::version(c).unwrap_or_default())))
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
                *installed.borrow_mut() = rows.iter().map(|(c, _)| *c).collect();
                let Some(found) = found.upgrade() else { return };
                found.set_text(&if rows.is_empty() {
                    "None found. Install Claude Code, OpenCode, Codex or Gemini CLI and sign in to it once in a terminal.".to_string()
                } else {
                    let list: Vec<String> = rows
                        .iter()
                        .map(|(c, v)| if v.is_empty() { c.label().to_string() } else { format!("{} {}", c.label(), short_version(v)) })
                        .collect();
                    format!("Found: {}", list.join(", "))
                });
                load_models();
            });
        }
        d.present();
    }
}

fn short_version(v: &str) -> &str {
    v.split_whitespace().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())).unwrap_or(v)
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
fn update_count(ok: &gtk::Button, checks: &[gtk::CheckButton], verb: &'static str, word: &'static str) {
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
    let ctype = if c.is_dir { "inode/directory".to_string() } else { gio::content_type_guess(Some(&c.path), None).0.to_string() };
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

/// Light Markdown (headings, bullets, **bold**, `code`) as Pango markup.
fn markdown_to_pango(md: &str) -> String {
    let mut out = vec![];
    for line in md.lines() {
        let t = line.trim_start();
        let (prefix, rest, heading) = if let Some(h) = t.strip_prefix("### ").or(t.strip_prefix("## ")).or(t.strip_prefix("# ")) {
            ("", h, true)
        } else if let Some(b) = t.strip_prefix("- ").or(t.strip_prefix("* ")) {
            ("  •  ", b, false)
        } else {
            ("", line, false)
        };
        let mut s = String::new();
        let esc = glib::markup_escape_text(rest).to_string();
        let mut bold = false;
        let mut italic = false;
        let mut code = false;
        let mut chars = esc.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '*' && chars.peek() == Some(&'*') && !code {
                chars.next();
                s.push_str(if bold { "</b>" } else { "<b>" });
                bold = !bold;
            } else if ch == '*' && !code && (italic || chars.peek().is_some_and(|c| !c.is_whitespace())) {
                s.push_str(if italic { "</i>" } else { "<i>" });
                italic = !italic;
            } else if ch == '`' {
                s.push_str(if code { "</tt>" } else { "<tt>" });
                code = !code;
            } else {
                s.push(ch);
            }
        }
        // Close what's still open, innermost first.
        if code {
            s.push_str("</tt>");
        }
        if italic {
            s.push_str("</i>");
        }
        if bold {
            s.push_str("</b>");
        }
        out.push(if heading { format!("<b>{s}</b>") } else { format!("{prefix}{s}") });
    }
    out.join("\n")
}

/// A larger, scrollable flat dialog for AI results and settings.
struct AiDialog {
    window: gtk::Window,
    scroll: gtk::ScrolledWindow,
    buttons: gtk::Box,
}

impl AiDialog {
    fn new(parent: &impl IsA<gtk::Window>, title: &str, subtitle: &str) -> Self {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .modal(true)
            .decorated(false)
            .default_width(620)
            .default_height(520)
            .build();
        window.add_css_class("rusty-dialog");
        window.add_css_class("ai-dialog");
        let bx = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(22)
            .margin_bottom(22)
            .margin_start(26)
            .margin_end(26)
            .build();
        let t = gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
        t.add_css_class("dialog-title");
        bx.append(&t);
        if !subtitle.is_empty() {
            let s = gtk::Label::builder().label(subtitle).xalign(0.0).wrap(true).build();
            s.add_css_class("dialog-body");
            bx.append(&s);
        }
        let scroll = gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        bx.append(&scroll);
        let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).margin_top(8).build();
        let close = gtk::Button::with_label("Close");
        // Handlers hold the window weakly: a strong ref from inside it would
        // keep the whole dialog alive after it closes.
        {
            let w = window.downgrade();
            close.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.destroy();
                }
            });
        }
        buttons.append(&close);
        bx.append(&buttons);
        window.set_child(Some(&bx));
        let keys = gtk::EventControllerKey::new();
        {
            let w = window.downgrade();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(w) = w.upgrade() {
                        w.destroy();
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(keys);
        AiDialog { window, scroll, buttons }
    }

    fn set_content(&self, w: &impl IsA<gtk::Widget>) {
        self.scroll.set_child(Some(w));
    }

    /// Turn "Close" into "Cancel" and add a main button.
    fn add_ok(&self, label: &str) -> gtk::Button {
        if let Some(close) = self.buttons.first_child().and_downcast::<gtk::Button>() {
            close.set_label("Cancel");
        }
        let ok = gtk::Button::with_label(label);
        ok.add_css_class("suggested");
        self.buttons.append(&ok);
        ok
    }

    fn present(&self) {
        self.window.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_valid_markup() {
        let m = markdown_to_pango("# Title\n- **bold** and `code` <tag> & more\nplain **unclosed *it\n2 * 3 = *six*");
        assert!(pango::parse_markup(&m, '\0').is_ok(), "{m}");
        assert!(m.starts_with("<b>Title</b>\n  •  <b>bold</b>"));
        assert!(m.contains("&lt;tag&gt; &amp;"));
        assert!(m.ends_with("2 * 3 = <i>six</i>"), "{m}");
    }
}
#[cfg(test)]
mod leak_tests {
    use super::*;

    /// A closed AI dialog must be freed, with its buttons and rows. Needs a
    /// display (e.g. `xvfb-run cargo test`); skipped without one.
    #[test]
    fn closed_dialogs_are_freed() {
        if gtk::init().is_err() {
            eprintln!("no display; skipping");
            return;
        }
        let parent = gtk::Window::new();
        let d = AiDialog::new(&parent, "t", "s");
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
        parent.destroy();
    }
}
