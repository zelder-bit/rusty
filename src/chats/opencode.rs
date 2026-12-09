//! OpenCode's session database.

use super::{Chat, Collector, Harness, MAX_AGE, OPENCODE, find_program, home, shorten, unix};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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
    use std::fs;
    use std::path::Path;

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
}
