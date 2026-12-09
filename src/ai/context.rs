//! What the model gets to see: a compact listing of a folder or of some
//! files, plus short text excerpts. Plain std::fs work for worker threads.
//!
//! Only names, types, sizes, dates and the first few hundred characters of
//! small text files leave the machine, and only for the action the user
//! picked.

use crate::fileops;
use gtk::{gio, glib};
use std::fs;
use std::path::{Path, PathBuf};

/// Most entries listed in one prompt.
pub const MAX_ENTRIES: usize = 400;
/// Text excerpts: at most this many files, this many chars each, this many in all.
const SNIPPET_FILES: usize = 24;
const SNIPPET_CHARS: usize = 600;
const SNIPPET_BUDGET: usize = 12_000;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
    pub ctype: String,
    /// Items inside, for folders.
    pub children: Option<usize>,
}

impl Entry {
    pub fn read(path: &Path) -> Option<Entry> {
        let name = path.file_name()?.to_string_lossy().into_owned();
        let meta = fs::metadata(path).ok()?;
        let is_dir = meta.is_dir();
        let mtime = fileops::mtime_secs(&meta);
        let ctype = fileops::content_type_of(path, is_dir);
        let children = is_dir.then(|| fs::read_dir(path).map(|r| r.count()).unwrap_or(0));
        Some(Entry { name, is_dir, size: if is_dir { 0 } else { meta.len() }, mtime, ctype, children })
    }

    /// One line for the prompt: `- name (PDF document, 1.2 MB, modified 2026-11-03)`.
    pub fn line(&self) -> String {
        let date = date(self.mtime);
        if self.is_dir {
            let n = self.children.unwrap_or(0);
            format!("- {}/ (folder, {n} item{}, modified {date})", self.name, if n == 1 { "" } else { "s" })
        } else {
            let ty = fileops::describe_type(&self.ctype, false);
            format!("- {} ({ty}, {}, modified {date})", self.name, fileops::human_size(self.size))
        }
    }
}

/// A folder's entries, sorted by name, without hidden ones unless asked.
/// Returns at most `MAX_ENTRIES` and the total count.
pub fn read_folder(dir: &Path, show_hidden: bool) -> Result<(Vec<Entry>, usize), String> {
    let rd = fs::read_dir(dir).map_err(|e| format!("Couldn't read “{}”: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| show_hidden || !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .collect();
    paths.sort_by_cached_key(|p| fileops::natural_key(&p.file_name().unwrap_or_default().to_string_lossy()));
    let total = paths.len();
    let entries = paths.iter().take(MAX_ENTRIES).filter_map(|p| Entry::read(p)).collect();
    Ok((entries, total))
}

/// The listing block for a prompt.
pub fn listing(entries: &[Entry], total: usize) -> String {
    let mut s: String = entries.iter().map(|e| e.line() + "\n").collect();
    if total > entries.len() {
        s.push_str(&format!("- … and {} more not shown\n", total - entries.len()));
    }
    if entries.is_empty() {
        s.push_str("(empty)\n");
    }
    s
}

/// The start of small text files among `entries` in `dir`, READMEs first
/// (they say the most about a folder).
pub fn snippets(dir: &Path, entries: &[Entry]) -> String {
    let mut order: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir && e.size > 0 && e.size < 5_000_000).collect();
    order.sort_by_key(|e| !e.name.to_lowercase().starts_with("readme"));
    excerpts(order.iter().map(|e| dir.join(&e.name)))
}

/// The start of each text file in `paths`, within the excerpt budget,
/// skipping anything that looks secret.
pub fn excerpts(paths: impl IntoIterator<Item = PathBuf>) -> String {
    let mut out = String::new();
    let mut files = 0;
    for path in paths {
        if files >= SNIPPET_FILES || out.len() >= SNIPPET_BUDGET {
            break;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if looks_secret(&name) || !path.is_file() {
            continue;
        }
        let Some(text) = text_start(&path) else { continue };
        if text.trim().is_empty() {
            continue;
        }
        out.push_str(&format!("--- {name} ---\n{}\n", text.trim_end()));
        files += 1;
    }
    out
}

/// Files whose contents are never sent: hidden files, keys, credentials.
pub fn looks_secret(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.')
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n.starts_with("id_ecdsa")
        || [".pem", ".key", ".p12", ".pfx", ".kdbx", ".gpg", ".asc", ".ovpn"].iter().any(|e| n.ends_with(e))
        || ["secret", "credential", "password", "passwd", "token", "apikey", "api_key", "api-key", "private", "wallet", ".env", "keystore"]
            .iter()
            .any(|w| n.contains(w))
}

/// The first `SNIPPET_CHARS` characters of a file, if it looks like text.
pub fn text_start(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0u8; SNIPPET_CHARS * 4];
    let n = fs::File::open(path).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.contains(&0) {
        return None;
    }
    let (ctype, _) = gio::content_type_guess(Some(path), Some(&buf[..]));
    let mime = gio::content_type_get_mime_type(&ctype).map(|m| m.to_string()).unwrap_or_default();
    let texty = mime.starts_with("text/")
        || ["json", "xml", "yaml", "toml", "javascript", "x-shellscript", "x-python", "sql", "csv", "markdown"]
            .iter()
            .any(|t| mime.contains(t));
    if !texty {
        return None;
    }
    let s = String::from_utf8_lossy(&buf);
    Some(s.chars().take(SNIPPET_CHARS).collect())
}

/// `YYYY-MM-DD` in local time ("unknown" for 0).
pub fn date(ts: u64) -> String {
    if ts == 0 {
        return "unknown".into();
    }
    glib::DateTime::from_unix_local(ts as i64)
        .ok()
        .and_then(|d| d.format("%Y-%m-%d").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// Today's date, so the model can resolve "last week".
pub fn today() -> String {
    glib::DateTime::now_local()
        .ok()
        .and_then(|d| d.format("%Y-%m-%d (%A)").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_files_are_never_excerpted() {
        for n in [".env", ".env.local", "credentials.json", "secrets.yaml", "id_rsa", "server.key", "cert.pem", "my-Passwords.txt", "prod.env", "github_token.txt"] {
            assert!(looks_secret(n), "{n}");
        }
        for n in ["README.md", "notes.txt", "Cargo.toml", "invoice.csv"] {
            assert!(!looks_secret(n), "{n}");
        }
    }
}
