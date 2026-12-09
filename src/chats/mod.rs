//! "Mentioned in recent chats": files and folders that coding agents read,
//! edited or searched in their recent sessions, read from the agents' own
//! session logs on disk.
//!
//! Each agent ("harness") is one `Harness`, in its own file: Claude Code
//! (`claude.rs`, JSON-lines logs) and OpenCode (`opencode.rs`, an SQLite
//! database). Another agent needs a type that can list its sessions and say
//! how to resume one, added to `HARNESSES`.
//!
//! Everything here is plain data and file reads, safe to run off the UI
//! thread. Nothing is read until the panel is opened, and parsed sessions are
//! cached by modification time, so reopening the panel is nearly free.

mod claude;
mod opencode;

use claude::ClaudeCode;
use opencode::OpenCode;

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
}

impl Chat {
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
    /// The command (program, then arguments) that resumes `chat`, or why it can't.
    fn resume_command(&self, chat: &Chat) -> Result<Vec<String>, String>;
}

pub static HARNESSES: &[&dyn Harness] = &[&ClaudeCode, &OpenCode];
const OPENCODE: usize = 1;

/// Whether any agent is installed, so the pane shows its "Recent chats" row.
pub fn any_available() -> bool {
    HARNESSES.iter().any(|h| h.available())
}

/// Recent chats from every agent, newest first, with mention paths checked.
pub fn recent_chats() -> Vec<Chat> {
    let mut all: Vec<Chat> = HARNESSES.iter().filter(|h| h.available()).flat_map(|h| h.recent(MAX_CHATS)).collect();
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
}
