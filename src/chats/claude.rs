//! Claude Code's session logs.

use super::{Chat, Collector, Harness, MAX_AGE, Resume, find_program, home, shorten, unix};

use gtk::glib;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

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

    /// Every session log under `dir` modified since `cutoff`, newest first.
    fn logs(dir: &Path, cutoff: SystemTime) -> Vec<(PathBuf, SystemTime)> {
        let mut logs = vec![];
        let Ok(projects) = fs::read_dir(dir) else { return logs };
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

    /// The `max` chats under `dir` with the latest messages since `cutoff`,
    /// newest first.
    ///
    /// Claude Code also writes to old logs when nobody is chatting (to add a
    /// title, or when a chat is only opened), so a log's modification time says
    /// which logs could be recent, and the messages inside say which are.
    fn recent_in(dir: &Path, max: usize, cutoff: SystemTime, cache: &mut Cache) -> Vec<Chat> {
        let mut chats: Vec<Chat> = vec![];
        let mut keep = vec![];
        for (path, mtime) in Self::logs(dir, cutoff) {
            // A log's last message is no newer than the log, so once `max` chats
            // are newer than this log, none of the remaining ones can make the list.
            if chats.iter().filter(|c| c.updated >= unix(mtime)).count() >= max {
                break;
            }
            let chat = match cache.get(&path) {
                Some((t, c)) if *t == mtime => c.clone(),
                _ => {
                    let c = parse_claude_log(&path, dir).map(|mut c| {
                        if c.updated == 0 {
                            c.updated = unix(mtime);
                        }
                        c
                    });
                    cache.insert(path.clone(), (mtime, c.clone()));
                    c
                }
            };
            keep.push(path);
            chats.extend(chat.filter(|c| !c.mentions.is_empty() && c.updated >= unix(cutoff)));
        }
        cache.retain(|p, _| keep.contains(p));
        chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
        chats.truncate(max);
        chats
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
        let cutoff = SystemTime::now().checked_sub(MAX_AGE).unwrap_or(UNIX_EPOCH);
        Self::recent_in(&Self::projects_dir(), max, cutoff, guard.get_or_insert_with(HashMap::new))
    }

    fn resume(&self, chat: &Chat) -> Result<Resume, String> {
        let h = home();
        let extra = [h.join(".local/bin"), h.join(".claude/local"), h.join(".npm-global/bin"), h.join("bin"), PathBuf::from("/usr/local/bin")];
        let bin = find_program("claude", &extra).ok_or("Couldn't find the claude command. Is Claude Code installed?")?;
        Ok(Resume::Terminal(vec![bin.to_string_lossy().into_owned(), "--resume".into(), chat.id.clone()]))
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

/// When a message was sent, if this is a real one: something the user typed or
/// the model wrote, not the notes Claude Code adds by itself.
fn message_time(v: &serde_json::Value) -> Option<u64> {
    let real = match v.get("type")?.as_str()? {
        "user" => typed_text(v).is_some(),
        "assistant" => v.get("message")?.get("model").and_then(|m| m.as_str()) != Some("<synthetic>"),
        _ => false,
    };
    if !real {
        return None;
    }
    let time = glib::DateTime::from_iso8601(v.get("timestamp")?.as_str()?, None).ok()?;
    u64::try_from(time.to_unix()).ok()
}

/// Read one session log. `updated` is the time of the last real message, or 0
/// if the log doesn't say. Lines are checked by substring first so that the
/// big ones (tool results, pasted images) are never parsed as JSON.
pub fn parse_claude_log(path: &Path, skip_under: &Path) -> Option<Chat> {
    let file = fs::File::open(path).ok()?;
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let mut cwd: Option<PathBuf> = None;
    let mut first_prompt: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut custom_title: Option<String> = None;
    let mut updated = 0;
    let mut found = Collector::default();

    for line in BufReader::new(file).split(b'\n') {
        let Ok(line) = line else { break };
        let Ok(line) = std::str::from_utf8(&line) else { continue };
        let assistant = line.contains("\"assistant\"");
        let tool_use = assistant && line.contains("\"tool_use\"");
        let user = line.contains("\"user\"") && (first_prompt.is_none() || !(line.contains("\"tool_result\"") || line.contains("\"base64\"")));
        let titled = line.contains("\"customTitle\"") || line.contains("\"summary\"");
        if !(assistant || user || titled || (cwd.is_none() && line.contains("\"cwd\""))) {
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
        updated = updated.max(message_time(&v).unwrap_or(0));
        if first_prompt.is_none() && v.get("type").and_then(|t| t.as_str()) == Some("user") {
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
        updated,
        mentions: found.into_mentions(),
        sessions: vec![],
        hidden: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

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

    #[test]
    fn dates_chats_by_their_last_message() {
        let dir = std::env::temp_dir().join(format!("rusty-chats-dates-{}", std::process::id()));
        let project = dir.join("p");
        fs::create_dir_all(&project).unwrap();
        let ts = |s: &str| glib::DateTime::from_iso8601(s, None).unwrap().to_unix() as u64;
        // Every log is written now, whenever its chat took place.
        let write = |name: &str, day: &str, extra: &[&str]| {
            let read = format!(
                r#"{{"type":"assistant","timestamp":"{day}T10:00:00.000Z","message":{{"model":"m","content":[{{"type":"tool_use","name":"Read","input":{{"file_path":"/p/a"}}}}]}}}}"#
            );
            fs::write(project.join(format!("{name}.jsonl")), [&[read.as_str()], extra].concat().join("\n")).unwrap();
        };
        write(
            "touched",
            "2026-12-10",
            &[
                r#"{"type":"user","isMeta":true,"timestamp":"2026-12-26T07:08:00.000Z","message":{"content":"Continue"}}"#,
                r#"{"type":"user","timestamp":"2026-12-26T07:08:00.000Z","message":{"content":"<command-name>/exit</command-name>"}}"#,
                r#"{"type":"assistant","timestamp":"2026-12-26T07:08:00.000Z","message":{"model":"<synthetic>","content":[]}}"#,
                r#"{"type":"custom-title","customTitle":"Old chat","timestamp":"2026-12-26T07:08:00.000Z"}"#,
            ],
        );
        write("typed", "2026-12-11", &[r#"{"type":"user","timestamp":"2026-12-12T10:00:00.000Z","message":{"content":"thanks"}}"#]);
        write("newest", "2026-12-20", &[]);
        write("expired", "2026-10-01", &[]);

        let cutoff = UNIX_EPOCH + std::time::Duration::from_secs(ts("2026-11-26T00:00:00Z"));
        // The real clock may be before the dates above, so list every log.
        for p in fs::read_dir(&project).unwrap().flatten() {
            let f = fs::File::options().write(true).open(p.path()).unwrap();
            f.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(ts("2026-12-26T07:08:00Z"))).unwrap();
        }
        let mut cache = HashMap::new();
        let mut list = |max| -> Vec<(String, u64)> {
            ClaudeCode::recent_in(&dir, max, cutoff, &mut cache).into_iter().map(|c| (c.id, c.updated)).collect()
        };
        let want = [
            ("newest".to_string(), ts("2026-12-20T10:00:00Z")),
            ("typed".to_string(), ts("2026-12-12T10:00:00Z")),
            ("touched".to_string(), ts("2026-12-10T10:00:00Z")),
        ];
        assert_eq!(list(15), want);
        assert_eq!(list(1), want[..1], "a short list still keeps the latest chat");
        fs::remove_dir_all(&dir).unwrap();
    }
}
