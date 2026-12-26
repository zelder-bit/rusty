//! "Mentioned in recent chats": files and folders that coding agents read,
//! edited or searched in their recent sessions, read from the agents' own
//! session logs on disk.
//!
//! Each agent ("harness") is one `Harness`, in its own file: Claude Code
//! (`claude.rs`, JSON-lines logs), OpenCode (`opencode.rs`, an SQLite
//! database) and T3 Code (`t3.rs`, an app that runs other agents and keeps its
//! own SQLite database). Another agent needs a type that can list its sessions and say
//! how to resume one, added to `HARNESSES`.
//!
//! Everything here is plain data and file reads, safe to run off the UI
//! thread. Nothing is read until the panel is opened, and parsed sessions are
//! cached by modification time, so reopening the panel is nearly free.

mod claude;
mod opencode;
mod t3;

use claude::ClaudeCode;
use opencode::OpenCode;
use t3::T3Code;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Sessions older than this aren't "recent".
const MAX_AGE: Duration = Duration::from_secs(30 * 86400);
/// How many sessions the panel lists.
pub const MAX_CHATS: usize = 15;

/// One file or folder an agent touched in a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub path: PathBuf,
    /// The agent changed it (Edit/Write), rather than only reading or searching.
    pub edited: bool,
    /// Filled in when the list is built: whether it still exists, and is a folder.
    pub exists: bool,
    pub is_dir: bool,
}

/// One chat (agent session).
#[derive(Clone, Debug)]
pub struct Chat {
    /// Index into `HARNESSES`.
    pub harness: usize,
    pub id: String,
    pub title: String,
    /// Folder the session ran in; resuming starts there.
    pub cwd: Option<PathBuf>,
    /// Last activity, in Unix seconds.
    pub updated: u64,
    /// Most recent first, each path once.
    pub mentions: Vec<Mention>,
    /// For an app that runs other agents, the agents' own sessions behind this
    /// chat, the one in use last. Empty for an agent's own chat.
    pub sessions: Vec<Session>,
    /// Archived or deleted in that app: not listed, and neither are `sessions`.
    pub hidden: bool,
}

/// An agent's session behind another app's chat.
#[derive(Clone, Debug)]
pub struct Session {
    /// The agent's name, e.g. "Codex".
    pub agent: String,
    /// Index into `HARNESSES`, if Rusty reads this agent too.
    pub harness: Option<usize>,
    pub id: String,
}

/// How to continue a chat.
#[derive(Debug, PartialEq, Eq)]
pub enum Resume {
    /// Run this program (then arguments) in a terminal.
    Terminal(Vec<String>),
    /// Open `link` in `app`, which handles `scheme` links. If it isn't
    /// installed, `in_terminal` resumes the agent behind the chat instead.
    App { link: String, scheme: &'static str, app: &'static str, in_terminal: Option<Vec<String>> },
}

impl Chat {
    /// Who the chat is with, e.g. "OpenCode" or "T3 · OpenCode".
    pub fn label(&self) -> String {
        match self.sessions.last() {
            Some(s) => format!("{} · {}", self.harness().name(), s.agent),
            None => self.harness().name().to_string(),
        }
    }

    pub fn harness(&self) -> &'static dyn Harness {
        HARNESSES[self.harness]
    }
}

pub trait Harness: Sync {
    /// Shown on each chat, e.g. "Claude Code".
    fn name(&self) -> &'static str;
    /// Cheap check (a stat or two) for whether this agent has any sessions here.
    fn available(&self) -> bool;
    /// The most recent sessions that mention files, newest first.
    fn recent(&self, max: usize) -> Vec<Chat>;
    /// How to continue `chat`, or why it can't be.
    fn resume(&self, chat: &Chat) -> Result<Resume, String>;
}

pub static HARNESSES: &[&dyn Harness] = &[&ClaudeCode, &OpenCode, &T3Code];
const CLAUDE_CODE: usize = 0;
const OPENCODE: usize = 1;
const T3_CODE: usize = 2;

/// Whether any agent is installed, so the pane shows its "Recent chats" row.
pub fn any_available() -> bool {
    HARNESSES.iter().any(|h| h.available())
}

/// Recent chats from every agent, newest first, with mention paths checked.
pub fn recent_chats() -> Vec<Chat> {
    let all = HARNESSES.iter().filter(|h| h.available()).flat_map(|h| h.recent(MAX_CHATS)).collect();
    let mut all = merge(all);
    all.sort_by_key(|c| std::cmp::Reverse(c.updated));
    all.truncate(MAX_CHATS);
    for chat in &mut all {
        for m in &mut chat.mentions {
            match fs::metadata(&m.path) {
                Ok(md) => {
                    m.exists = true;
                    m.is_dir = md.is_dir();
                }
                Err(_) => m.exists = false,
            }
        }
    }
    all
}

/// Show each chat once: fold an agent's session into the app chat it belongs
/// to, then drop chats that are hidden or mention no files.
fn merge(all: Vec<Chat>) -> Vec<Chat> {
    let (mut apps, own): (Vec<Chat>, Vec<Chat>) = all.into_iter().partition(|c| !c.sessions.is_empty() || c.hidden);
    let mut rest = vec![];
    for chat in own {
        let Some(app) = apps.iter_mut().find(|a| a.sessions.iter().any(|s| s.harness == Some(chat.harness) && s.id == chat.id)) else {
            rest.push(chat);
            continue;
        };
        app.updated = app.updated.max(chat.updated);
        for m in chat.mentions {
            match app.mentions.iter_mut().find(|x| x.path == m.path) {
                Some(x) => x.edited |= m.edited,
                None => app.mentions.push(m),
            }
        }
    }
    rest.extend(apps);
    rest.retain(|c| !c.hidden && !c.mentions.is_empty());
    rest
}

fn unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Find a program in PATH or in the usual per-user install folders, which a
/// desktop session's PATH often lacks.
fn find_program(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(extra_dirs.iter().cloned()).map(|d| d.join(name)).find(|p| {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Gathers the paths a session's tool calls name, most recent mention last.
#[derive(Default)]
struct Collector {
    /// path -> (order of last mention, edited)
    seen: HashMap<PathBuf, (usize, bool)>,
    order: usize,
}

impl Collector {
    fn add(&mut self, path: &str, edited: bool, cwd: Option<&Path>, skip_under: &Path) {
        let path = path.trim();
        if path.is_empty() {
            return;
        }
        let mut p = PathBuf::from(path);
        if p.is_relative() {
            match cwd {
                Some(c) => p = c.join(p),
                None => return,
            }
        }
        if p.starts_with(skip_under) {
            return;
        }
        self.order += 1;
        let e = self.seen.entry(p).or_insert((0, false));
        e.0 = self.order;
        e.1 |= edited;
    }

    /// Most recently mentioned first.
    fn into_mentions(self) -> Vec<Mention> {
        let mut v: Vec<(PathBuf, (usize, bool))> = self.seen.into_iter().collect();
        v.sort_by_key(|m| std::cmp::Reverse(m.1.0));
        v.into_iter().map(|(path, (_, edited))| Mention { path, edited, exists: true, is_dir: false }).collect()
    }
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_on_char_boundaries() {
        assert_eq!(shorten("héllo wörld", 6), "héllo…");
        assert_eq!(shorten("short", 10), "short");
    }

    #[test]
    fn shows_a_chat_run_by_an_app_once() {
        let mention = |p: &str, edited| Mention { path: p.into(), edited, exists: true, is_dir: false };
        let chat = |harness, id: &str, updated, mentions| Chat {
            harness,
            id: id.into(),
            title: id.into(),
            cwd: None,
            updated,
            mentions,
            sessions: vec![],
            hidden: false,
        };
        let run_by_t3 = |c: Chat, session: &str| Chat {
            sessions: vec![Session { agent: "OpenCode".into(), harness: Some(OPENCODE), id: session.into() }],
            ..c
        };
        let merged = merge(vec![
            chat(OPENCODE, "ses_own", 1, vec![mention("/a", false)]),
            chat(OPENCODE, "ses_t3", 9, vec![mention("/a", true), mention("/b", false)]),
            chat(OPENCODE, "ses_archived", 3, vec![mention("/a", true)]),
            // The same id from another agent is another chat.
            chat(CLAUDE_CODE, "ses_t3", 4, vec![mention("/c", false)]),
            run_by_t3(chat(T3_CODE, "t3", 5, vec![mention("/a", false)]), "ses_t3"),
            run_by_t3(chat(T3_CODE, "no files", 5, vec![]), "ses_unknown"),
            Chat { hidden: true, ..run_by_t3(chat(T3_CODE, "archived", 5, vec![]), "ses_archived") },
        ]);
        let got: Vec<(String, &str, u64)> = merged.iter().map(|c| (c.label(), c.id.as_str(), c.updated)).collect();
        assert_eq!(got, [("OpenCode".into(), "ses_own", 1), ("Claude Code".into(), "ses_t3", 4), ("T3 · OpenCode".into(), "t3", 9)]);
        assert_eq!(merged[2].mentions, [mention("/a", true), mention("/b", false)]);
    }
}
