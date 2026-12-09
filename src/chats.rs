//! "Mentioned in recent chats": files and folders that coding agents read,
//! edited or searched in their recent sessions, read from the agents' own
//! session logs on disk.
//!
//! Each agent ("harness") is one `Harness`: Claude Code (JSON-lines logs) and
//! OpenCode (an SQLite database). Another agent needs a type that can list
//! its sessions and say how to resume one, added to `HARNESSES`.
//!
//! Everything here is plain data and file reads, safe to run off the UI
//! thread. Nothing is read until the panel is opened, and parsed sessions are
//! cached by modification time, so reopening the panel is nearly free.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

// ------------------------------------------------------------------ Claude Code

/// Claude Code keeps one JSON-lines log per session in
/// `~/.claude/projects/<project>/<session id>.jsonl` (or under `$CLAUDE_CONFIG_DIR`).
pub struct ClaudeCode;

/// Parsed sessions by log path, with the log's mtime when parsed.
type Cache = HashMap<PathBuf, (SystemTime, Option<Chat>)>;
static CLAUDE_CACHE: Mutex<Option<Cache>> = Mutex::new(None);

impl ClaudeCode {
    fn config_dir() -> PathBuf {
        match std::env::var_os("CLAUDE_CONFIG_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => home().join(".claude"),
        }
    }

    fn projects_dir() -> PathBuf {
        Self::config_dir().join("projects")
    }

    /// Every session log modified within `MAX_AGE`, newest first.
    fn logs() -> Vec<(PathBuf, SystemTime)> {
        let cutoff = SystemTime::now().checked_sub(MAX_AGE).unwrap_or(UNIX_EPOCH);
        let mut logs = vec![];
        let Ok(projects) = fs::read_dir(Self::projects_dir()) else { return logs };
        for project in projects.flatten() {
            let Ok(entries) = fs::read_dir(project.path()) else { continue };
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().is_none_or(|x| x != "jsonl") {
                    continue;
                }
                let Ok(mtime) = e.metadata().and_then(|m| m.modified()) else { continue };
                if mtime >= cutoff {
                    logs.push((p, mtime));
                }
            }
        }
        logs.sort_by_key(|l| std::cmp::Reverse(l.1));
        logs
    }
}

impl Harness for ClaudeCode {
    fn name(&self) -> &'static str {
        "Claude Code"
    }

    fn available(&self) -> bool {
        Self::projects_dir().is_dir()
    }

    fn recent(&self, max: usize) -> Vec<Chat> {
        let mut guard = CLAUDE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(HashMap::new);
        let own_dir = Self::projects_dir();
        let mut chats = vec![];
        let mut keep = vec![];
        for (path, mtime) in Self::logs() {
            if chats.len() >= max {
                break;
            }
            let chat = match cache.get(&path) {
                Some((t, c)) if *t == mtime => c.clone(),
                _ => {
                    let c = parse_claude_log(&path, &own_dir).map(|mut c| {
                        c.updated = unix(mtime);
                        c
                    });
                    cache.insert(path.clone(), (mtime, c.clone()));
                    c
                }
            };
            keep.push(path);
            chats.extend(chat.filter(|c| !c.mentions.is_empty()));
        }
        cache.retain(|p, _| keep.contains(p));
        chats
    }

    fn resume_command(&self, chat: &Chat) -> Result<Vec<String>, String> {
        let h = home();
        let extra = [h.join(".local/bin"), h.join(".claude/local"), h.join(".npm-global/bin"), h.join("bin"), PathBuf::from("/usr/local/bin")];
        let bin = find_program("claude", &extra).ok_or("Couldn't find the claude command. Is Claude Code installed?")?;
        Ok(vec![bin.to_string_lossy().into_owned(), "--resume".into(), chat.id.clone()])
    }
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

/// What a Claude Code tool call says about a path.
fn tool_mention(name: &str, input: &serde_json::Value) -> Option<(String, bool)> {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_string);
    match name {
        "Edit" | "MultiEdit" | "Write" => s("file_path").map(|p| (p, true)),
        "NotebookEdit" => s("notebook_path").map(|p| (p, true)),
        "Read" => s("file_path").map(|p| (p, false)),
        "Glob" | "Grep" | "LS" => s("path").map(|p| (p, false)),
        _ => None,
    }
}

/// A user's typed message, if this is one (not a tool result or a command).
fn typed_text(v: &serde_json::Value) -> Option<String> {
    if v.get("isMeta").and_then(|m| m.as_bool()) == Some(true) {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .find(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"))
            .and_then(|p| p.get("text")?.as_str())
            .map(str::to_string)?,
        _ => return None,
    };
    let text = text.trim();
    // Slash commands, hook output and interruptions are wrapped in tags.
    if text.is_empty() || text.starts_with('<') || text.starts_with("[Request interrupted") || text.starts_with("Caveat:") {
        return None;
    }
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Read one session log. Lines are checked by substring first so that the
/// big ones (tool results, pasted images) are never parsed as JSON.
pub fn parse_claude_log(path: &Path, skip_under: &Path) -> Option<Chat> {
    let file = fs::File::open(path).ok()?;
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let mut cwd: Option<PathBuf> = None;
    let mut first_prompt: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut custom_title: Option<String> = None;
    let mut found = Collector::default();

    for line in BufReader::new(file).split(b'\n') {
        let Ok(line) = line else { break };
        let Ok(line) = std::str::from_utf8(&line) else { continue };
        let tool_use = line.contains("\"tool_use\"") && line.contains("\"assistant\"");
        let user = first_prompt.is_none() && line.contains("\"user\"");
        let titled = line.contains("\"customTitle\"") || line.contains("\"summary\"");
        if !(tool_use || user || titled || (cwd.is_none() && line.contains("\"cwd\""))) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
            cwd = Some(PathBuf::from(c));
        }
        if let Some(t) = v.get("customTitle").and_then(|t| t.as_str()) {
            custom_title = Some(t.to_string());
        }
        if v.get("type").and_then(|t| t.as_str()) == Some("summary") {
            if let Some(s) = v.get("summary").and_then(|s| s.as_str()) {
                summary = Some(s.to_string());
            }
        }
        if user && v.get("type").and_then(|t| t.as_str()) == Some("user") {
            first_prompt = typed_text(&v);
        }
        if !tool_use {
            continue;
        }
        let Some(parts) = v.get("message").and_then(|m| m.get("content")).and_then(|c| c.as_array()) else { continue };
        for part in parts {
            if part.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                continue;
            }
            let (Some(name), Some(input)) = (part.get("name").and_then(|n| n.as_str()), part.get("input")) else { continue };
            if let Some((p, edited)) = tool_mention(name, input) {
                found.add(&p, edited, cwd.as_deref(), skip_under);
            }
        }
    }

    let title = custom_title.or(summary).or(first_prompt).unwrap_or_else(|| "Untitled chat".into());
    Some(Chat {
        harness: 0,
        id,
        title: shorten(&title, 120),
        cwd,
        updated: 0,
        mentions: found.into_mentions(),
    })
}

// ------------------------------------------------------------------ OpenCode

/// OpenCode keeps its sessions in an SQLite database,
/// `~/.local/share/opencode/opencode.db` (or `opencode-<channel>.db`). Its
/// 2.x schema has `session_v2` and `session_part`; 1.x has `session` and
/// `part`. Both store a tool call as JSON with its arguments under
/// `state.input`, named by `name` (2.x) or `tool` (1.x).
pub struct OpenCode;

impl OpenCode {
    fn data_dir() -> PathBuf {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d).join("opencode"),
            _ => home().join(".local/share/opencode"),
        }
    }

    /// Every OpenCode database, most recently written first.
    fn databases() -> Vec<PathBuf> {
        if let Some(p) = std::env::var_os("OPENCODE_DB").filter(|p| !p.is_empty() && p != ":memory:") {
            let p = PathBuf::from(p);
            return vec![if p.is_absolute() { p } else { Self::data_dir().join(p) }];
        }
        let Ok(entries) = fs::read_dir(Self::data_dir()) else { return vec![] };
        let mut dbs: Vec<(PathBuf, SystemTime)> = entries
            .flatten()
            .filter(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n.starts_with("opencode") && n.ends_with(".db")
            })
            .filter_map(|e| Some((e.path(), e.metadata().and_then(|m| m.modified()).ok()?)))
            .collect();
        dbs.sort_by_key(|d| std::cmp::Reverse(d.1));
        dbs.into_iter().map(|d| d.0).collect()
    }
}

/// What an OpenCode tool call says about paths: the tool's name and its input.
fn opencode_mentions(name: &str, input: &serde_json::Value, found: &mut Collector, cwd: Option<&Path>, skip_under: &Path) {
    let name = name.to_ascii_lowercase();
    let edited = ["edit", "write", "patch"].iter().any(|w| name.contains(w));
    let reads = edited || ["read", "glob", "grep", "list", "ls"].iter().any(|w| name == *w);
    if !reads {
        return;
    }
    for key in ["filePath", "file_path", "path"] {
        if let Some(p) = input.get(key).and_then(|v| v.as_str()) {
            found.add(p, edited, cwd, skip_under);
        }
    }
    // apply_patch names its files inside the patch text.
    if let Some(patch) = input.get("patchText").or_else(|| input.get("patch")).and_then(|v| v.as_str()) {
        for line in patch.lines() {
            for tag in ["*** Add File:", "*** Update File:", "*** Delete File:", "*** Move to:"] {
                if let Some(p) = line.strip_prefix(tag) {
                    found.add(p, true, cwd, skip_under);
                }
            }
        }
    }
}

/// Read recent sessions from one OpenCode database.
pub fn read_opencode_db(db: &Path, max: usize, since_ms: i64, skip_under: &Path) -> rusqlite::Result<Vec<Chat>> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_millis(250))?;
    let columns = |table: &str| -> Vec<String> {
        conn.prepare(&format!("PRAGMA table_info({table})"))
            .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(1))?.collect())
            .unwrap_or_default()
    };
    // (session table, part table, extra filter on parts)
    let (sessions, parts, part_filter) = if !columns("session_v2").is_empty() {
        ("session_v2", "session_part", "type = 'tool'")
    } else if !columns("session").is_empty() {
        ("session", "part", "json_extract(data, '$.type') = 'tool'")
    } else {
        return Ok(vec![]);
    };
    let cols = columns(sessions);
    let has = |c: &str| cols.iter().any(|x| x == c);
    let mut filter = vec!["time_updated >= ?1".to_string()];
    // Subagent sessions can't be resumed on their own; archived ones are put away.
    for c in ["parent_id", "time_archived"] {
        if has(c) {
            filter.push(format!("{c} IS NULL"));
        }
    }
    let title = if has("title") { "title" } else { "NULL" };
    let sql = format!(
        "SELECT id, {title}, directory, time_updated FROM {sessions} WHERE {} ORDER BY time_updated DESC LIMIT ?2",
        filter.join(" AND ")
    );
    let rows: Vec<(String, Option<String>, Option<String>, i64)> = conn
        .prepare(&sql)?
        .query_map(rusqlite::params![since_ms, (max * 3) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;

    let mut part_q = conn.prepare(&format!(
        "SELECT coalesce(json_extract(data, '$.name'), json_extract(data, '$.tool')), json_extract(data, '$.state.input') \
         FROM {parts} WHERE session_id = ?1 AND {part_filter} ORDER BY time_created"
    ))?;
    let mut chats = vec![];
    for (id, title, dir, updated) in rows {
        if chats.len() >= max {
            break;
        }
        let cwd = dir.map(PathBuf::from);
        let mut found = Collector::default();
        let calls = part_q.query_map([&id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))?;
        for (name, input) in calls.flatten() {
            let (Some(name), Some(input)) = (name, input) else { continue };
            let Ok(input) = serde_json::from_str::<serde_json::Value>(&input) else { continue };
            opencode_mentions(&name, &input, &mut found, cwd.as_deref(), skip_under);
        }
        let mentions = found.into_mentions();
        if mentions.is_empty() {
            continue;
        }
        let title = title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled chat".into());
        chats.push(Chat {
            harness: OPENCODE,
            id,
            title: shorten(&title, 120),
            cwd,
            // OpenCode stores milliseconds.
            updated: (updated / 1000).max(0) as u64,
            mentions,
        });
    }
    Ok(chats)
}

impl Harness for OpenCode {
    fn name(&self) -> &'static str {
        "OpenCode"
    }

    fn available(&self) -> bool {
        !Self::databases().is_empty()
    }

    fn recent(&self, max: usize) -> Vec<Chat> {
        let since = SystemTime::now().checked_sub(MAX_AGE).map(unix).unwrap_or(0) as i64 * 1000;
        let skip = Self::data_dir();
        let mut chats: Vec<Chat> = vec![];
        for db in Self::databases() {
            match read_opencode_db(&db, max, since, &skip) {
                Ok(found) => {
                    for c in found {
                        if !chats.iter().any(|x| x.id == c.id) {
                            chats.push(c);
                        }
                    }
                }
                Err(e) => eprintln!("rusty: couldn't read OpenCode sessions in {}: {e}", db.display()),
            }
        }
        chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
        chats.truncate(max);
        chats
    }

    fn resume_command(&self, chat: &Chat) -> Result<Vec<String>, String> {
        let h = home();
        let extra = [h.join(".opencode/bin"), h.join(".local/bin"), h.join(".bun/bin"), h.join(".npm-global/bin"), h.join("bin"), PathBuf::from("/usr/local/bin")];
        let bin = find_program("opencode", &extra).ok_or("Couldn't find the opencode command. Is OpenCode installed?")?;
        Ok(vec![bin.to_string_lossy().into_owned(), "--session".into(), chat.id.clone()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_claude_code_log() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("0b6c2a8e-1111-2222-3333-444455556666.jsonl");
        let lines = [
            r#"{"type":"user","cwd":"/home/me/proj","sessionId":"x","isMeta":true,"message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","cwd":"/home/me/proj","sessionId":"x","message":{"role":"user","content":"Fix the   sidebar\nfont please"}}"#,
            r#"{"type":"assistant","cwd":"/home/me/proj","message":{"role":"assistant","content":[{"type":"text","text":"ok"},{"type":"tool_use","id":"1","name":"Read","input":{"file_path":"/home/me/proj/src/a.rs"}}]}}"#,
            r#"{"type":"user","cwd":"/home/me/proj","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"1","content":"huge"}]}}"#,
            r#"{"type":"assistant","cwd":"/home/me/proj","message":{"role":"assistant","content":[{"type":"tool_use","id":"2","name":"Edit","input":{"file_path":"src/b.rs","old_string":"a","new_string":"b"}},{"type":"tool_use","id":"3","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"assistant","cwd":"/home/me/proj","message":{"role":"assistant","content":[{"type":"tool_use","id":"4","name":"Read","input":{"file_path":"/home/me/.claude/projects/p/x.txt"}},{"type":"tool_use","id":"5","name":"Grep","input":{"pattern":"x","path":"/home/me/proj/docs"}}]}}"#,
            "not json at all",
        ];
        fs::write(&log, lines.join("\n")).unwrap();
        let chat = parse_claude_log(&log, Path::new("/home/me/.claude/projects")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(chat.id, "0b6c2a8e-1111-2222-3333-444455556666");
        assert_eq!(chat.title, "Fix the sidebar font please");
        assert_eq!(chat.cwd.as_deref(), Some(Path::new("/home/me/proj")));
        let got: Vec<(&str, bool)> = chat.mentions.iter().map(|m| (m.path.to_str().unwrap(), m.edited)).collect();
        assert_eq!(got, [("/home/me/proj/docs", false), ("/home/me/proj/src/b.rs", true), ("/home/me/proj/src/a.rs", false)]);
    }

    #[test]
    fn titles_prefer_custom_then_summary() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-title-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("s.jsonl");
        fs::write(
            &log,
            [
                r#"{"type":"summary","summary":"Sidebar font fix","leafUuid":"u"}"#,
                r#"{"type":"user","cwd":"/p","message":{"role":"user","content":"hello"}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        assert_eq!(parse_claude_log(&log, Path::new("/nope")).unwrap().title, "Sidebar font fix");
        fs::write(&log, r#"{"type":"custom-title","customTitle":"My chat","sessionId":"s"}"#).unwrap();
        assert_eq!(parse_claude_log(&log, Path::new("/nope")).unwrap().title, "My chat");
        fs::remove_dir_all(&dir).unwrap();
    }


    fn opencode_fixture(dir: &Path, v2: bool) -> PathBuf {
        let db = dir.join(if v2 { "opencode.db" } else { "opencode-v1.db" });
        let _ = fs::remove_file(&db);
        let c = rusqlite::Connection::open(&db).unwrap();
        let now = (unix(SystemTime::now()) * 1000) as i64;
        let (s, p, name_key) = if v2 { ("session_v2", "session_part", "name") } else { ("session", "part", "tool") };
        c.execute_batch(&format!(
            "CREATE TABLE {s} (id TEXT, title TEXT, directory TEXT, parent_id TEXT, time_archived INTEGER, time_updated INTEGER);
             CREATE TABLE {p} (session_id TEXT, type TEXT, time_created INTEGER, data TEXT);"
        ))
        .unwrap();
        let ins_s = format!("INSERT INTO {s} VALUES (?1, ?2, '/w/app', ?3, NULL, ?4)");
        c.execute(&ins_s, rusqlite::params!["ses_1", "Port the parser", None::<String>, now]).unwrap();
        c.execute(&ins_s, rusqlite::params!["ses_child", "subagent", "ses_1", now]).unwrap();
        let part = |sid: &str, t: i64, data: serde_json::Value| {
            c.execute(&format!("INSERT INTO {p} VALUES (?1, 'tool', ?2, ?3)"), rusqlite::params![sid, t, data.to_string()]).unwrap();
        };
        part("ses_1", 1, serde_json::json!({"type":"tool", name_key:"read", "state":{"status":"completed","input":{"filePath":"/w/app/a.rs"}}}));
        part("ses_1", 2, serde_json::json!({"type":"tool", name_key:"apply_patch", "state":{"status":"completed","input":{"patchText":"*** Begin Patch\n*** Update File: src/b.rs\n@@\n*** End Patch"}}}));
        part("ses_1", 3, serde_json::json!({"type":"tool", name_key:"bash", "state":{"input":{"command":"ls /etc"}}}));
        part("ses_child", 4, serde_json::json!({"type":"tool", name_key:"read", "state":{"input":{"filePath":"/w/app/c.rs"}}}));
        db
    }

    #[test]
    fn reads_opencode_databases() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-oc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for v2 in [true, false] {
            let db = opencode_fixture(&dir, v2);
            let chats = read_opencode_db(&db, 10, 0, Path::new("/nope")).unwrap();
            assert_eq!(chats.len(), 1, "v2={v2}: the subagent session is left out");
            let c = &chats[0];
            assert_eq!((c.id.as_str(), c.title.as_str()), ("ses_1", "Port the parser"));
            assert_eq!(c.harness().name(), "OpenCode");
            let got: Vec<(&str, bool)> = c.mentions.iter().map(|m| (m.path.to_str().unwrap(), m.edited)).collect();
            assert_eq!(got, [("/w/app/src/b.rs", true), ("/w/app/a.rs", false)], "v2={v2}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shortens_on_char_boundaries() {
        assert_eq!(shorten("héllo wörld", 6), "héllo…");
        assert_eq!(shorten("short", 10), "short");
    }
}
