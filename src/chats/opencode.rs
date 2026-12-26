//! OpenCode's session database.

use super::{Chat, Collector, Harness, MAX_AGE, OPENCODE, Resume, find_program, home, shorten, unix};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// OpenCode keeps its sessions in an SQLite database,
/// `~/.local/share/opencode/opencode.db` (or `opencode-<channel>.db`). Its
/// 2.x schema has `session_v2`, `session_message` and `session_part`; 1.x has
/// `session`, `message` and `part`. Both store a tool call as JSON with its
/// arguments under `state.input`, named by `name` (2.x) or `tool` (1.x).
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

/// What one stored tool call says about paths.
fn opencode_call(call: &serde_json::Value, found: &mut Collector, cwd: Option<&Path>, skip_under: &Path) {
    let Some(name) = call.get("name").or_else(|| call.get("tool")).and_then(|n| n.as_str()) else { return };
    if let Some(input) = call.pointer("/state/input") {
        opencode_mentions(name, input, found, cwd, skip_under);
    }
    // In Code Mode the agent runs one script, `execute`, which calls the tools.
    if name != "execute" {
        return;
    }
    for inner in call.pointer("/state/metadata/toolCalls").and_then(|c| c.as_array()).into_iter().flatten() {
        // A name with a dot is another server's tool, whose paths may not be files here.
        if let (Some(tool), Some(input)) = (inner.get("tool").and_then(|t| t.as_str()).filter(|t| !t.contains('.')), inner.get("input")) {
            opencode_mentions(tool, input, found, cwd, skip_under);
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
    // (session table, message table, filter for messages someone typed or the
    // model wrote, tool calls of session ?1 as JSON in order)
    let (sessions, messages, real, calls) = if !columns("session_v2").is_empty() {
        // Sessions converted from 1.x keep their tool calls inside the messages;
        // newer ones have a row for each. One session can have both.
        let mut calls = "SELECT j.value AS data, m.time_created AS t, j.key AS n \
             FROM session_message m, json_each(CASE WHEN json_valid(m.data) THEN m.data ELSE '{}' END, '$.content') j \
             WHERE m.session_id = ?1 AND m.type = 'assistant' AND j.type = 'object' AND json_extract(j.value, '$.type') = 'tool'"
            .to_string();
        if !columns("session_part").is_empty() {
            calls += " UNION ALL SELECT data, time_created, ordinal FROM session_part WHERE session_id = ?1 AND type = 'tool'";
        }
        ("session_v2", "session_message", "m.type IN ('user', 'assistant')", calls)
    } else if !columns("session").is_empty() {
        let calls = "SELECT data, time_created AS t, id AS n FROM part WHERE session_id = ?1 AND json_extract(data, '$.type') = 'tool'";
        ("session", "message", "1", calls.to_string())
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
    // `time_updated` also moves when a session is only renamed or switched to
    // another model, so it says which sessions could be recent, and their last
    // message says which are.
    let sql = format!(
        "SELECT * FROM (SELECT id, {title}, directory, coalesce( \
             (SELECT max(m.time_created) FROM {messages} m WHERE m.session_id = s.id AND {real}), time_updated) AS last \
         FROM {sessions} s WHERE {}) WHERE last >= ?1 ORDER BY last DESC",
        filter.join(" AND ")
    );
    let rows: Vec<(String, Option<String>, Option<String>, i64)> = conn
        .prepare(&sql)?
        .query_map([since_ms], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;

    let mut call_q = conn.prepare(&format!("SELECT data FROM ({calls}) ORDER BY t, n"))?;
    let mut chats = vec![];
    for (id, title, dir, updated) in rows {
        if chats.len() >= max {
            break;
        }
        let cwd = dir.map(PathBuf::from);
        let mut found = Collector::default();
        for call in call_q.query_map([&id], |r| r.get::<_, String>(0))?.flatten() {
            let Ok(call) = serde_json::from_str::<serde_json::Value>(&call) else { continue };
            opencode_call(&call, &mut found, cwd.as_deref(), skip_under);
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
            sessions: vec![],
            hidden: false,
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

    fn resume(&self, chat: &Chat) -> Result<Resume, String> {
        let h = home();
        let extra = [h.join(".opencode/bin"), h.join(".local/bin"), h.join(".bun/bin"), h.join(".npm-global/bin"), h.join("bin"), PathBuf::from("/usr/local/bin")];
        let bin = find_program("opencode", &extra).ok_or("Couldn't find the opencode command. Is OpenCode installed?")?;
        Ok(Resume::Terminal(vec![bin.to_string_lossy().into_owned(), "--session".into(), chat.id.clone()]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    /// The clock in OpenCode's milliseconds, on a whole second.
    fn now_ms() -> i64 {
        (unix(SystemTime::now()) * 1000) as i64
    }

    /// `now` is when its chat was last used.
    fn opencode_fixture(dir: &Path, v2: bool, now: i64) -> PathBuf {
        let db = dir.join(if v2 { "opencode.db" } else { "opencode-v1.db" });
        let _ = fs::remove_file(&db);
        let c = rusqlite::Connection::open(&db).unwrap();
        let (s, m, p, name_key) = if v2 { ("session_v2", "session_message", "session_part", "name") } else { ("session", "message", "part", "tool") };
        c.execute_batch(&format!(
            "CREATE TABLE {s} (id TEXT, title TEXT, directory TEXT, parent_id TEXT, time_archived INTEGER, time_updated INTEGER);
             CREATE TABLE {m} (id TEXT, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE {p} (id INTEGER PRIMARY KEY, ordinal INTEGER, session_id TEXT, type TEXT, time_created INTEGER, data TEXT);"
        ))
        .unwrap();
        let ins_s = format!("INSERT INTO {s} VALUES (?1, ?2, '/w/app', ?3, NULL, ?4)");
        c.execute(&ins_s, rusqlite::params!["ses_1", "Port the parser", None::<String>, now]).unwrap();
        c.execute(&ins_s, rusqlite::params!["ses_child", "subagent", "ses_1", now]).unwrap();
        let part = |sid: &str, t: i64, data: serde_json::Value| {
            c.execute(&format!("INSERT INTO {p} (session_id, type, time_created, data) VALUES (?1, 'tool', ?2, ?3)"), rusqlite::params![sid, t, data.to_string()]).unwrap();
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
            let db = opencode_fixture(&dir, v2, now_ms());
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

    /// Adds a session with one message at `last`, and `updated` as its own time.
    fn add_session(c: &rusqlite::Connection, v2: bool, id: &str, last: i64, updated: i64, message: &serde_json::Value) {
        let (s, m) = if v2 { ("session_v2", "session_message") } else { ("session", "message") };
        c.execute(&format!("INSERT INTO {s} VALUES (?1, ?1, '/w/app', NULL, NULL, ?2)"), rusqlite::params![id, updated]).unwrap();
        c.execute(
            &format!("INSERT INTO {m} VALUES (?1, ?1, 'assistant', ?2, ?3)"),
            rusqlite::params![id, last, message.to_string()],
        )
        .unwrap();
    }

    fn add_part(c: &rusqlite::Connection, v2: bool, id: &str, data: &serde_json::Value) {
        let p = if v2 { "session_part" } else { "part" };
        c.execute(&format!("INSERT INTO {p} (session_id, type, time_created, data) VALUES (?1, 'tool', 1, ?2)"), rusqlite::params![id, data.to_string()])
            .unwrap();
    }

    #[test]
    fn dates_opencode_chats_by_their_last_message() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-oc-dates-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for v2 in [true, false] {
            let now = now_ms();
            let db = opencode_fixture(&dir, v2, now);
            let c = rusqlite::Connection::open(&db).unwrap();
            let day = 86_400_000;
            let read = serde_json::json!({"type":"tool", "name":"read", "tool":"read", "state":{"input":{"filePath":"/w/app/a.rs"}}});
            // Renamed just now, but last used 3 and 40 days ago.
            for (id, last, updated) in [("ses_renamed", now - 3 * day, now + 5000), ("ses_old", now - 40 * day, now + 5000), ("ses_used", now - day, now - day)] {
                add_session(&c, v2, id, last, updated, &serde_json::json!({}));
                add_part(&c, v2, id, &read);
            }
            // The app adds a row when a turn ends or tools change; nobody wrote those.
            if v2 {
                c.execute("INSERT INTO session_message VALUES ('i', 'ses_renamed', 'idle', ?1, '{}')", [now]).unwrap();
            }
            let chats = read_opencode_db(&db, 10, now - 30 * day, Path::new("/nope")).unwrap();
            let got: Vec<(&str, u64)> = chats.iter().map(|c| (c.id.as_str(), c.updated)).collect();
            let secs = |ms: i64| (ms / 1000) as u64;
            assert_eq!(got, [("ses_1", secs(now)), ("ses_used", secs(now - day)), ("ses_renamed", secs(now - 3 * day))], "v2={v2}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_converted_and_code_mode_chats() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-oc-conv-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let now = now_ms();
        let db = opencode_fixture(&dir, true, now);
        let c = rusqlite::Connection::open(&db).unwrap();
        // OpenCode 2.x leaves the tool calls of a 1.x session inside its messages.
        let converted = serde_json::json!({"content":[
            {"type":"text", "text":"ok"},
            {"type":"tool", "name":"read", "state":{"input":{"filePath":"/w/app/old.rs"}}},
            {"type":"tool", "name":"write", "state":{"input":{"filePath":"/w/app/new.rs"}}},
        ]});
        add_session(&c, true, "ses_converted", now + 2000, now + 2000, &converted);
        add_session(&c, true, "ses_script", now + 1000, now + 1000, &serde_json::json!({"content":[]}));
        let script = serde_json::json!({"type":"tool", "name":"execute", "state":{
            "input":{"code":"…"},
            "metadata":{"toolCalls":[
                {"tool":"read", "status":"completed", "input":{"path":"src/in.rs"}},
                {"tool":"edit", "status":"completed", "input":{"path":"/w/app/out.rs"}},
                {"tool":"github.edit_file", "status":"completed", "input":{"path":"elsewhere.rs"}},
            ]},
        }});
        add_part(&c, true, "ses_script", &script);
        // One damaged message doesn't hide the rest.
        c.execute("INSERT INTO session_message VALUES ('bad', 'ses_script', 'assistant', ?1, 'not json')", [now]).unwrap();

        let chats = read_opencode_db(&db, 2, 0, Path::new("/nope")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let got: Vec<(&str, Vec<(&str, bool)>)> =
            chats.iter().map(|c| (c.id.as_str(), c.mentions.iter().map(|m| (m.path.to_str().unwrap(), m.edited)).collect())).collect();
        assert_eq!(
            got,
            [
                ("ses_converted", vec![("/w/app/new.rs", true), ("/w/app/old.rs", false)]),
                ("ses_script", vec![("/w/app/out.rs", true), ("/w/app/src/in.rs", false)]),
            ]
        );
    }
}
