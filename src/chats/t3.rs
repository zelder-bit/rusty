//! T3 Code's chat history.

use super::{CLAUDE_CODE, Chat, Collector, Harness, MAX_AGE, OPENCODE, Resume, Session, T3_CODE, home, shorten, unix};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// T3 Code is an app that runs other agents: OpenCode, Claude Code, Codex and
/// more. It keeps every chat, whichever agent ran it, in one SQLite database,
/// `~/.t3/userdata/statev2.sqlite` (or under `$T3CODE_HOME`). The agent
/// usually logs the same chat too, so each `Chat` lists the agent's own
/// sessions and `merge` shows it once.
pub struct T3Code;

impl T3Code {
    fn state_dir() -> PathBuf {
        let base = match std::env::var_os("T3CODE_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => home().join(".t3"),
        };
        base.join("userdata")
    }

    fn database() -> PathBuf {
        Self::state_dir().join("statev2.sqlite")
    }
}

/// An agent's name from T3's id for it.
fn agent_name(driver: &str) -> &str {
    match driver {
        "opencode" => "OpenCode",
        "claudeAgent" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "cursor" | "grok" => "Grok Build",
        "githubCopilot" => "GitHub Copilot",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "pi" => "Pi",
        "acpRegistry" => "ACP agent",
        other => other,
    }
}

/// What one step of a T3 chat says about paths.
fn t3_mentions(step: &serde_json::Value, found: &mut Collector, cwd: Option<&Path>, skip_under: &Path) {
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    if s(step, "type").as_deref() == Some("file_change") {
        let changes: Vec<String> =
            step.get("changes").and_then(|c| c.as_array()).into_iter().flatten().filter_map(|c| s(c, "path")).collect();
        if changes.is_empty() {
            // Without a path, T3 puts the tool's name here instead.
            let placeholder = |f: &str| f.ends_with(" result") || ["file", "edit", "write", "patch", "apply_patch"].contains(&f);
            if let Some(f) = s(step, "fileName").filter(|f| !placeholder(f)) {
                found.add(&f, true, cwd, skip_under);
            }
        }
        for p in changes {
            found.add(&p, true, cwd, skip_under);
        }
        return;
    }
    let tool = s(step, "toolName").unwrap_or_default().to_ascii_lowercase();
    if !["read", "glob", "grep", "list", "ls"].contains(&tool.as_str()) {
        return;
    }
    let Some(input) = step.get("input") else { return };
    if let Some(p) = ["filePath", "file_path", "path"].iter().find_map(|k| s(input, k)) {
        found.add(&p, false, cwd, skip_under);
    }
}

/// Read recent chats from T3's database: up to `max` that mention files. Also
/// returned, with no mentions, are chats passed on the way that mention none or
/// were put away (`hidden`), because their agent may list them as its own.
pub fn read_t3_db(db: &Path, max: usize, since: u64, skip_under: &Path) -> rusqlite::Result<Vec<Chat>> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_millis(250))?;
    // T3 stores times as ISO text. A thread's `updated_at` also moves when it's
    // only settled or renamed, so the last message dates it.
    let mut thread_q = conn.prepare(
        "SELECT * FROM ( \
             SELECT t.thread_id, t.title, \
                 coalesce(json_extract(t.payload_json, '$.worktreePath'), p.workspace_root), \
                 CAST(strftime('%s', coalesce( \
                     (SELECT max(m.created_at) FROM orchestration_v2_projection_messages m \
                      WHERE m.thread_id = t.thread_id AND m.role IN ('user', 'assistant')), \
                     t.updated_at)) AS INTEGER) AS last, \
                 t.archived_at IS NOT NULL OR t.deleted_at IS NOT NULL \
                     OR coalesce(json_extract(t.payload_json, '$.lineage.relationshipToParent'), '') = 'subagent', \
                 t.active_provider_thread_id \
             FROM orchestration_v2_projection_threads t LEFT JOIN projection_projects p ON p.project_id = t.project_id \
         ) WHERE last >= ?1 ORDER BY last DESC",
    )?;
    type Row = (String, String, Option<String>, i64, bool, Option<String>);
    let rows: Vec<Row> = thread_q
        .query_map([since as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<Result<_, _>>()?;

    // A chat can switch agents; the one in use now comes last.
    let mut session_q = conn.prepare(
        "SELECT json_extract(payload_json, '$.driver'), json_extract(payload_json, '$.nativeThreadRef.nativeId') \
         FROM orchestration_v2_projection_provider_threads WHERE thread_id = ?1 AND owner_node_id IS NULL \
         ORDER BY provider_thread_id IS ?2, last_run_ordinal",
    )?;
    let mut step_q = conn.prepare(
        "SELECT payload_json FROM orchestration_v2_projection_turn_items \
         WHERE thread_id = ?1 AND type IN ('file_change', 'dynamic_tool') AND status = 'completed' ORDER BY ordinal",
    )?;
    let mut chats = vec![];
    let mut listed = 0;
    for (id, title, dir, updated, hidden, active) in rows {
        if listed >= max {
            break;
        }
        let sessions: Vec<Session> = session_q
            .query_map(rusqlite::params![id, active], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))?
            .flatten()
            .filter_map(|(driver, native)| {
                let driver = driver?;
                let harness = match driver.as_str() {
                    "opencode" => Some(OPENCODE),
                    "claudeAgent" => Some(CLAUDE_CODE),
                    _ => None,
                };
                Some(Session { agent: agent_name(&driver).to_string(), harness, id: native.unwrap_or_default() })
            })
            .collect();
        let cwd = dir.map(PathBuf::from);
        let mut found = Collector::default();
        if !hidden {
            for step in step_q.query_map([&id], |r| r.get::<_, String>(0))?.flatten() {
                if let Ok(step) = serde_json::from_str(&step) {
                    t3_mentions(&step, &mut found, cwd.as_deref(), skip_under);
                }
            }
        }
        let mentions = found.into_mentions();
        listed += usize::from(!mentions.is_empty());
        let title = if title.trim().is_empty() { "Untitled chat" } else { title.trim() };
        chats.push(Chat {
            harness: T3_CODE,
            id,
            title: shorten(title, 120),
            cwd,
            updated: updated.max(0) as u64,
            mentions,
            sessions,
            hidden,
        });
    }
    Ok(chats)
}

/// The link that opens a chat in the T3 Code desktop app.
fn t3_link(environment: &str, thread: &str) -> String {
    // Everything but plain letters, digits, "-" and "_" is escaped, as T3 does.
    let escape = |s: &str| -> String {
        s.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect()
    };
    format!("t3code://threads/{}/{}", escape(environment), escape(thread))
}

impl Harness for T3Code {
    fn name(&self) -> &'static str {
        "T3"
    }

    fn available(&self) -> bool {
        Self::database().is_file()
    }

    fn recent(&self, max: usize) -> Vec<Chat> {
        let since = SystemTime::now().checked_sub(MAX_AGE).map(unix).unwrap_or(0);
        // T3's database is its own business and may change. Its chats then show
        // up as their agent's, as if T3 wasn't there.
        read_t3_db(&Self::database(), max, since, &Self::state_dir()).unwrap_or_else(|e| {
            eprintln!("rusty: couldn't read T3 Code chats: {e}");
            vec![]
        })
    }

    fn resume(&self, chat: &Chat) -> Result<Resume, String> {
        let in_terminal = match chat.sessions.last() {
            Some(Session { harness: Some(h), id, .. }) if !id.is_empty() => {
                let own = Chat { harness: *h, id: id.clone(), ..chat.clone() };
                match own.harness().resume(&own) {
                    Ok(Resume::Terminal(argv)) => Some(argv),
                    _ => None,
                }
            }
            _ => None,
        };
        let env = fs::read_to_string(Self::state_dir().join("environment-id")).unwrap_or_default();
        match (env.trim(), in_terminal) {
            ("", Some(argv)) => Ok(Resume::Terminal(argv)),
            ("", None) => Err("Couldn't find this chat's T3 Code setup".into()),
            (env, in_terminal) => Ok(Resume::App { link: t3_link(env, &chat.id), scheme: "t3code", app: "T3 Code", in_terminal }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, params};
    use serde_json::json;

    /// The tables and columns Rusty reads, as T3 Code 0.1.18 has them.
    fn fixture(db: &Path) -> Connection {
        let _ = fs::remove_file(db);
        let c = Connection::open(db).unwrap();
        c.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT, workspace_root TEXT);
             CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT, project_id TEXT, title TEXT, active_provider_thread_id TEXT,
                 updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT, thread_id TEXT, owner_node_id TEXT,
                 last_run_ordinal INTEGER, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_messages (thread_id TEXT, role TEXT, created_at TEXT);
             CREATE TABLE orchestration_v2_projection_turn_items (thread_id TEXT, ordinal INTEGER, type TEXT, status TEXT, payload_json TEXT);
             INSERT INTO projection_projects VALUES ('p', '/w/app');",
        )
        .unwrap();
        c
    }

    /// A thread last touched on 26 December whose last message is from `day`.
    fn thread(c: &Connection, id: &str, day: u32, archived: Option<&str>, extra: serde_json::Value) {
        c.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES (?1, 'p', ?1, ?1 || '-now', '2026-12-26T12:00:00.000Z', ?2, NULL, ?3)",
            params![id, archived, extra.to_string()],
        )
        .unwrap();
        c.execute("INSERT INTO orchestration_v2_projection_messages VALUES (?1, 'user', ?2)", params![id, format!("2026-12-{day:02}T08:00:00.500Z")])
            .unwrap();
    }

    fn session(c: &Connection, thread: &str, name: &str, run: i64, driver: &str, native: &str) {
        let data = json!({"driver": driver, "nativeThreadRef": {"driver": driver, "nativeId": native}});
        c.execute(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES (?1, ?2, NULL, ?3, ?4)",
            params![format!("{thread}-{name}"), thread, run, data.to_string()],
        )
        .unwrap();
    }

    fn step(c: &Connection, thread: &str, n: i64, status: &str, data: serde_json::Value) {
        c.execute(
            "INSERT INTO orchestration_v2_projection_turn_items VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread, n, data["type"].as_str(), status, data.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn reads_t3_chats_of_any_agent() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-t3-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("statev2.sqlite");
        let c = fixture(&db);
        let read = |p: &str| json!({"type":"dynamic_tool", "toolName":"read", "input":{"path":p}});

        thread(&c, "opencode", 10, None, json!({"worktreePath": null}));
        session(&c, "opencode", "now", 1, "opencode", "ses_1");
        step(&c, "opencode", 1, "completed", read("/w/app/a.rs"));
        step(&c, "opencode", 2, "completed", json!({"type":"file_change", "fileName":"/w/app/b.rs"}));
        step(&c, "opencode", 3, "completed", json!({"type":"dynamic_tool", "toolName":"todowrite", "input":{"path":"x"}}));
        // T3 puts a name here when it has no path, and this edit never happened.
        step(&c, "opencode", 4, "completed", json!({"type":"file_change", "fileName":"apply_patch"}));
        step(&c, "opencode", 5, "failed", json!({"type":"file_change", "fileName":"/w/app/failed.rs"}));

        // Began with Claude Code, then switched to Codex, in its own worktree.
        thread(&c, "switched", 12, None, json!({"worktreePath": "/w/tree"}));
        session(&c, "switched", "now", 2, "codex", "cdx");
        session(&c, "switched", "before", 1, "claudeAgent", "cld");
        step(&c, "switched", 1, "completed", json!({"type":"file_change", "fileName":"c.rs", "changes":[
            {"operation":"update", "path":"c.rs"}, {"operation":"add", "path":"d.rs"}]}));

        thread(&c, "archived", 11, Some("2026-12-20T00:00:00.000Z"), json!({}));
        session(&c, "archived", "now", 1, "opencode", "ses_2");
        step(&c, "archived", 1, "completed", read("/w/app/a.rs"));
        thread(&c, "subagent", 11, None, json!({"lineage":{"relationshipToParent":"subagent"}}));
        thread(&c, "old", 1, None, json!({}));
        step(&c, "old", 1, "completed", read("/w/app/a.rs"));

        // 5 December 2026, 00:00 UTC
        let since = 1_796_428_800;
        let chats = read_t3_db(&db, 10, since, Path::new("/nope")).unwrap();
        let first = read_t3_db(&db, 1, since, Path::new("/nope")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let shown: Vec<&Chat> = chats.iter().filter(|c| !c.hidden).collect();
        let got: Vec<(&str, String, u64)> = shown.iter().map(|c| (c.id.as_str(), c.label(), (c.updated - since) / 86400)).collect();
        assert_eq!(got, [("switched", "T3 · Codex".into(), 7), ("opencode", "T3 · OpenCode".into(), 5)]);
        let files = |c: &Chat| -> Vec<(String, bool)> { c.mentions.iter().map(|m| (m.path.display().to_string(), m.edited)).collect() };
        assert_eq!(files(shown[0]), [("/w/tree/d.rs".into(), true), ("/w/tree/c.rs".into(), true)]);
        assert_eq!(files(shown[1]), [("/w/app/b.rs".into(), true), ("/w/app/a.rs".into(), false)]);
        let sessions: Vec<(Option<usize>, &str)> = shown[0].sessions.iter().map(|s| (s.harness, s.id.as_str())).collect();
        assert_eq!(sessions, [(Some(CLAUDE_CODE), "cld"), (None, "cdx")]);
        // An archived chat still names its session, so OpenCode's copy is left out too.
        assert!(chats.iter().any(|c| c.hidden && c.mentions.is_empty() && c.sessions.iter().any(|s| s.id == "ses_2")));
        assert_eq!(first.len(), 1);
    }

    #[test]
    fn links_to_t3_chats() {
        assert_eq!(t3_link("d42f-0e", "mcp:95 8.a"), "t3code://threads/d42f-0e/mcp%3A95%208%2Ea");
    }
}
