//! Run the user's own AI command-line tool, non-interactively.
//!
//! Safety rules, for every CLI:
//! - Run it in a fresh private folder under `$XDG_RUNTIME_DIR/rusty-ai/`,
//!   never in the folder being browsed: Claude Code and OpenCode load
//!   settings, hooks and plugins (which are code) from the working directory
//!   and its parents.
//! - Give it no tools, or read-only ones. Rusty applies any change itself.
//! - Send the prompt on stdin, so file names never end up in `ps` output.
//! - Only run the unmodified binary with the user's own login; never read
//!   its credential files.

use super::{Provider, extract_json};
use gtk::glib;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Longest Rusty waits for one answer.
const TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cli {
    Claude,
    OpenCode,
    Codex,
    Gemini,
}

impl Cli {
    /// Also the order "Automatic" tries them in.
    pub const ALL: [Cli; 4] = [Cli::Claude, Cli::OpenCode, Cli::Codex, Cli::Gemini];

    /// The program name, also used in settings ids.
    pub fn id(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::OpenCode => "opencode",
            Cli::Codex => "codex",
            Cli::Gemini => "gemini",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Cli::Claude => "Claude Code",
            Cli::OpenCode => "OpenCode",
            Cli::Codex => "Codex",
            Cli::Gemini => "Gemini CLI",
        }
    }

    /// Where the program is: PATH first, then the places installers put it
    /// that a desktop session's PATH often lacks.
    pub fn find(self) -> Option<PathBuf> {
        find_program(self.id())
    }

    /// Models to offer before the user has typed one ("" = the CLI's default).
    /// OpenCode's list comes from `opencode models` (see [`list_models`]).
    pub fn preset_models(self) -> &'static [&'static str] {
        match self {
            Cli::Claude => &["sonnet", "opus", "haiku"],
            _ => &[],
        }
    }
}

/// `name` on PATH or in a usual per-user install folder.
pub fn find_program(name: &str) -> Option<PathBuf> {
    if let Some(p) = glib::find_program_in_path(name) {
        return Some(p);
    }
    let home = glib::home_dir();
    [
        ".local/bin",
        "bin",
        ".opencode/bin",
        ".bun/bin",
        ".npm-global/bin",
        ".cargo/bin",
        ".claude/local",
        ".volta/bin",
        "node_modules/.bin",
    ]
    .iter()
    .map(|d| home.join(d).join(name))
    .chain(["/usr/local/bin", "/opt/homebrew/bin"].iter().map(|d| Path::new(d).join(name)))
    .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

pub struct CliProvider {
    pub cli: Cli,
    pub program: PathBuf,
    /// "" = the CLI's default model.
    pub model: String,
}

impl Provider for CliProvider {
    fn label(&self) -> String {
        if self.model.is_empty() {
            self.cli.label().to_string()
        } else {
            format!("{} ({})", self.cli.label(), self.model)
        }
    }

    fn ask(&self, prompt: &str, schema: &Value, stop: &AtomicBool) -> Result<Value, String> {
        let dir = WorkDir::new()?;
        let call = self.command(&dir.path, prompt, &schema.to_string())?;
        let run = run_with_input(call.cmd, &call.stdin, TIMEOUT, Some(stop)).map_err(|e| if stop.load(Ordering::Relaxed) { e } else { self.explain(&e) })?;
        match self.read_reply(&run, call.out_file) {
            Ok(v) => Ok(v),
            Err(e) => {
                let detail = if e.is_empty() { tail(&run.stderr, &run.stdout) } else { e };
                Err(self.explain(&detail))
            }
        }
    }
}

/// One CLI request, ready to run.
struct Call {
    cmd: Command,
    /// What goes on stdin: the prompt, with the schema for CLIs that lack a schema flag.
    stdin: String,
    /// Where the CLI writes its answer, for one (Codex) that doesn't print it.
    out_file: Option<PathBuf>,
}

impl CliProvider {
    /// The command line and stdin for this CLI, run in the private folder `dir`.
    fn command(&self, dir: &Path, prompt: &str, schema_text: &str) -> Result<Call, String> {
        let mut cmd = Command::new(&self.program);
        let mut out_file = None;
        // CLIs without a schema flag get the schema in the prompt.
        let with_schema = || {
            format!("{prompt}\n\nReply with only a JSON object that matches this JSON Schema, no other text:\n{schema_text}\n")
        };
        let stdin = match self.cli {
            Cli::Claude => {
                cmd.args(["-p", "--output-format", "json", "--json-schema", schema_text])
                    .args(["--tools", "", "--permission-mode", "dontAsk"])
                    .args(["--no-session-persistence", "--strict-mcp-config"]);
                prompt.to_string()
            }
            Cli::OpenCode => {
                // Flags differ between OpenCode 1.x and 2.x, so only pass the
                // ones this install's `opencode run --help` lists.
                let flags = run_flags(&self.program);
                cmd.args(["run", "--format", "json"]);
                if flags.contains("--pure") {
                    cmd.arg("--pure"); // 1.x: no external plugins
                }
                if flags.contains("--standalone") {
                    // 2.x: a private server for this call, so it never borrows a
                    // background server's folder, tools or settings.
                    cmd.arg("--standalone");
                }
                if flags.contains("--archived") {
                    cmd.arg("--archived"); // 2.x: keep Rusty's calls out of your session list
                }
                // Deny every tool: we only want text.
                cmd.env("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"*":"deny"}}"#);
                with_schema()
            }
            Cli::Codex => {
                let schema_path = dir.join("schema.json");
                let out = dir.join("answer.txt");
                std::fs::write(&schema_path, schema_text).map_err(|e| format!("Couldn't write a temp file: {e}"))?;
                cmd.args(["exec", "--skip-git-repo-check", "--ephemeral", "--sandbox", "read-only"])
                    .arg("--output-schema")
                    .arg(&schema_path)
                    .arg("-o")
                    .arg(&out);
                out_file = Some(out);
                prompt.to_string()
            }
            Cli::Gemini => {
                cmd.args(["--output-format", "json", "-p", "Follow the instructions above."]);
                with_schema()
            }
        };
        if !self.model.is_empty() {
            cmd.args(["--model", &self.model]);
        }
        if self.cli == Cli::Codex {
            cmd.arg("-"); // read the prompt from stdin
        }
        cmd.current_dir(dir).env("NO_COLOR", "1").env("TERM", "dumb");
        Ok(Call { cmd, stdin, out_file })
    }

    /// The JSON answer in a finished run's output. An empty error means the
    /// output said nothing useful (the caller shows the CLI's own output).
    fn read_reply(&self, run: &Run, out_file: Option<PathBuf>) -> Result<Value, String> {
        match self.cli {
            Cli::Claude => parse_claude(&run.stdout),
            Cli::OpenCode => parse_opencode(&run.stdout),
            Cli::Codex => match out_file.and_then(|p| std::fs::read_to_string(p).ok()) {
                Some(text) if run.success => extract_json(&text).ok_or_else(|| "no JSON in the reply".to_string()),
                _ => Err(String::new()),
            },
            Cli::Gemini => parse_gemini(&run.stdout),
        }
    }

    /// An error with a hint about the usual fix.
    fn explain(&self, detail: &str) -> String {
        let detail = detail.trim();
        let hint = format!("If it keeps failing, run “{}” once in a terminal to check it's signed in.", self.cli.id());
        if detail.is_empty() {
            format!("{} didn't answer. {hint}", self.cli.label())
        } else {
            format!("{}: {detail}. {hint}", self.cli.label())
        }
    }
}

/// `claude -p --output-format json`: one result object.
fn parse_claude(stdout: &str) -> Result<Value, String> {
    let v = extract_json(stdout).ok_or_else(String::new)?;
    if v["is_error"].as_bool() == Some(true) || v["subtype"].as_str().is_some_and(|s| s != "success") {
        let msg = v["result"].as_str().or(v["subtype"].as_str()).unwrap_or("failed");
        return Err(msg.to_string());
    }
    if v["structured_output"].is_object() {
        return Ok(v["structured_output"].clone());
    }
    v["result"].as_str().and_then(extract_json).ok_or_else(|| "no JSON in the reply".into())
}

/// `opencode run --format json`: newline-delimited events. The shape isn't
/// documented, so take any `text` parts and any `error` message we can find.
fn parse_opencode(stdout: &str) -> Result<Value, String> {
    let mut text = String::new();
    let mut error = None;
    for line in stdout.lines() {
        let Ok(ev) = serde_json::from_str::<Value>(line) else { continue };
        let ty = ev["type"].as_str().unwrap_or("");
        if ty == "error" {
            let e = &ev["error"];
            let msg = e["data"]["message"].as_str().or(e["message"].as_str()).or(e["name"].as_str());
            error = Some(msg.unwrap_or("error").to_string());
        } else if let Some(t) = ev["part"]["text"].as_str().filter(|_| ev["part"]["type"] == "text" || ty == "text") {
            text.push_str(t);
        }
    }
    if let Some(v) = extract_json(&text) {
        return Ok(v);
    }
    Err(error.unwrap_or_else(|| if text.is_empty() { String::new() } else { "no JSON in the reply".into() }))
}

/// `gemini --output-format json`: `{response, stats, error}`.
fn parse_gemini(stdout: &str) -> Result<Value, String> {
    let v = extract_json(stdout).ok_or_else(String::new)?;
    if let Some(msg) = v["error"]["message"].as_str() {
        return Err(msg.to_string());
    }
    v["response"].as_str().and_then(extract_json).ok_or_else(|| "no JSON in the reply".into())
}

/// The last few useful lines of output, for an error message.
fn tail(stderr: &str, stdout: &str) -> String {
    let src = if stderr.trim().is_empty() { stdout } else { stderr };
    let lines: Vec<&str> = src.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let start = lines.len().saturating_sub(3);
    let s = lines[start..].join(" ");
    if s.chars().count() > 300 { s.chars().take(300).collect::<String>() + "…" } else { s }
}

/// The `--flags` that `<program> run --help` lists, cached per program
/// (keyed by path and modification time, so an upgrade is noticed).
fn run_flags(program: &Path) -> std::collections::HashSet<String> {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Mutex, OnceLock};
    type Cache = Mutex<HashMap<(PathBuf, Option<std::time::SystemTime>), HashSet<String>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let key = (program.to_path_buf(), program.metadata().and_then(|m| m.modified()).ok());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(f) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return f;
    }
    let flags = WorkDir::new()
        .ok()
        .and_then(|dir| {
            let mut cmd = Command::new(program);
            cmd.args(["run", "--help"]).current_dir(&dir.path).env("NO_COLOR", "1");
            run_with_input(cmd, "", Duration::from_secs(20), None).ok()
        })
        .map(|r| parse_flags(&format!("{}\n{}", r.stdout, r.stderr)))
        .unwrap_or_default();
    if let Ok(mut c) = cache.lock() {
        c.insert(key, flags.clone());
    }
    flags
}

/// Every `--long-flag` named in a help text.
fn parse_flags(help: &str) -> std::collections::HashSet<String> {
    help.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| w.starts_with("--") && w.len() > 2)
        .map(String::from)
        .collect()
}

/// Models OpenCode knows about (`opencode models`), for the settings list.
/// Other CLIs return their presets.
pub fn list_models(cli: Cli) -> Vec<String> {
    let presets = || cli.preset_models().iter().map(|s| s.to_string()).collect();
    if cli != Cli::OpenCode {
        return presets();
    }
    let (Some(program), Ok(dir)) = (cli.find(), WorkDir::new()) else { return presets() };
    let mut cmd = Command::new(program);
    cmd.arg("models").current_dir(&dir.path).env("NO_COLOR", "1");
    match run_with_input(cmd, "", Duration::from_secs(30), None) {
        Ok(r) => r
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| l.contains('/') && !l.contains(' '))
            .map(String::from)
            .collect(),
        Err(_) => vec![],
    }
}

/// `<cli> --version`, first line, or None if it isn't installed or fails.
pub fn version(cli: Cli) -> Option<String> {
    let program = cli.find()?;
    let dir = WorkDir::new().ok()?;
    let mut cmd = Command::new(program);
    cmd.arg("--version").current_dir(&dir.path);
    let r = run_with_input(cmd, "", Duration::from_secs(15), None).ok()?;
    r.stdout.lines().map(str::trim).find(|l| !l.is_empty()).map(String::from)
}

struct Run {
    success: bool,
    stdout: String,
    stderr: String,
}

/// Run `cmd` with `input` on stdin, killing it after `timeout`.
/// Run `cmd` with `input` on stdin; give up after `timeout`, or when `stop` is set.
fn run_with_input(mut cmd: Command, input: &str, timeout: Duration, stop: Option<&AtomicBool>) -> Result<Run, String> {
    use std::os::unix::process::CommandExt;
    // Its own process group, so a timeout also stops anything it started
    // (which could otherwise hold the output pipes open forever).
    cmd.process_group(0);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't start it ({e})"))?;
    let mut stdin = child.stdin.take();
    let input = input.to_string();
    let writer = std::thread::spawn(move || {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(input.as_bytes());
        }
        drop(stdin); // EOF
    });
    let reader = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = reader(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() > timeout || stop.is_some_and(|s| s.load(Ordering::Relaxed)) => {
                let _ = Command::new("kill").arg("-KILL").arg(format!("-{}", child.id())).status();
                let _ = child.kill();
                let _ = child.wait();
                if start.elapsed() > timeout {
                    return Err(format!("no answer after {} seconds", timeout.as_secs()));
                }
                return Err("Stopped.".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    Ok(Run {
        success: status.success(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// A private, empty working folder, removed when dropped.
struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    fn new() -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        static N: AtomicU64 = AtomicU64::new(0);
        let base = glib::user_runtime_dir().join("rusty-ai");
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true).mode(0o700);
        b.create(&base).map_err(|e| format!("Couldn't make a temp folder: {e}"))?;
        let name = format!("{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed), glib::monotonic_time());
        let path = base.join(name);
        b.recursive(false).create(&path).map_err(|e| format!("Couldn't make a temp folder: {e}"))?;
        Ok(WorkDir { path })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A tiny schema for "are you there?" checks from the settings dialog.
pub fn ping_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["ok"],
        "properties": {"ok": {"type": "boolean"}}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude() {
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":"","structured_output":{"answer":"hi"}}"#;
        assert_eq!(parse_claude(ok).unwrap()["answer"], "hi");
        let text = r#"{"type":"result","subtype":"success","is_error":false,"result":"```json\n{\"answer\":\"yo\"}\n```"}"#;
        assert_eq!(parse_claude(text).unwrap()["answer"], "yo");
        let err = r#"{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key · Please run /login"}"#;
        assert!(parse_claude(err).unwrap_err().contains("Invalid API key"));
    }

    #[test]
    fn parses_opencode() {
        let ok = concat!(
            r#"{"type":"step_start","part":{"type":"step-start"}}"#, "\n",
            r#"{"type":"text","part":{"type":"text","text":"{\"answer\":"}}"#, "\n",
            r#"{"type":"text","part":{"type":"text","text":"\"hi\"}"}}"#, "\n",
            r#"{"type":"step_finish","part":{"type":"step-finish"}}"#, "\n",
        );
        // Text parts may be split; they're joined before parsing.
        assert_eq!(parse_opencode(ok).unwrap()["answer"], "hi");
        let one = r#"{"type":"text","part":{"type":"text","text":"{\"answer\":\"hi\"}"}}"#;
        assert_eq!(parse_opencode(one).unwrap()["answer"], "hi");
        let err = r#"{"type":"error","error":{"name":"APIError","data":{"message":"invalid key"}}}"#;
        assert_eq!(parse_opencode(err).unwrap_err(), "invalid key");
    }

    #[test]
    fn reads_flags_from_help() {
        // OpenCode 1.19
        let help = "Options:\n      --pure         run without external plugins   [boolean]\n  -m, --model  model (provider/model)\n      --format       format: default or json";
        let f = parse_flags(help);
        assert!(f.contains("--pure") && f.contains("--model") && f.contains("--format"));
        assert!(!f.contains("--standalone"));
        // OpenCode 2.4.2 (trimmed): --standalone is a global flag, --pure is gone.
        let help = "FLAGS\n  --model, -m string        Model to use in the format provider/model#variant\n  --format choice           Output format (choices: default, json)\n  --archived                Create the session archived\n\nGLOBAL FLAGS\n  --log-level <all|trace>    Sets the minimum log level\n  --standalone                                                        Run with a private server instead of the background service";
        let f = parse_flags(help);
        assert!(f.contains("--standalone") && f.contains("--archived") && f.contains("--format"));
        assert!(!f.contains("--pure"));
    }

    #[test]
    fn parses_gemini() {
        let ok = "Loaded cached credentials.\n{\"response\":\"{\\\"answer\\\":\\\"hi\\\"}\",\"stats\":{}}";
        assert_eq!(parse_gemini(ok).unwrap()["answer"], "hi");
        let err = r#"{"error":{"type":"auth","message":"Please sign in"}}"#;
        assert_eq!(parse_gemini(err).unwrap_err(), "Please sign in");
    }

    #[test]
    fn runs_with_stdin_and_timeout() {
        let mut cmd = Command::new("cat");
        cmd.current_dir("/");
        let r = run_with_input(cmd, "hello", Duration::from_secs(5), None).unwrap();
        assert!(r.success);
        assert_eq!(r.stdout, "hello");
        // A child that leaves a grandchild holding the pipes still times out promptly.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & sleep 30"]);
        let t = Instant::now();
        assert!(run_with_input(cmd, "", Duration::from_millis(200), None).is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
