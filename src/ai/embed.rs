//! The built-in, offline search model: a small multilingual embedding model
//! (IBM Granite Embedding 97M R2, int8, Apache-2.0) run with ONNX Runtime.
//!
//! Nothing ships with Rusty. AI Settings downloads three pinned files (the
//! model, its tokenizer and the ONNX Runtime library) into
//! `~/.local/share/rusty/search/`, checks each one's SHA-256, and only then
//! moves it into place. The runtime is loaded with `dlopen` the first time a
//! search needs it, so Rusty starts and runs the same without it.
//!
//! [`Index`] keeps the vectors of file names in `~/.cache/rusty/` keyed by
//! path, size and modification time, so a folder is only read in full once.

use super::context;
use super::search::Candidate;
use crate::fileops::Kind;
use gtk::glib;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Vector size of the model.
pub const DIM: usize = 384;
/// Stored with the cached vectors; a new model clears them.
const MODEL_ID: &str = "granite-embedding-97m-multilingual-r2@d0638e6/quint8_avx2";
/// Longest text the model reads, in tokens. File names are far shorter;
/// text excerpts get cut here.
const MAX_TOKENS: usize = 128;
/// Texts run together in one go. Only texts of the same token length share a
/// batch: padding shifts this model's vectors enough to change rankings.
const BATCH: usize = 32;

const HF: &str = "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883";
const ORT: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0";

/// One file to fetch: saved as `file` in [`dir`]. A `member` means the
/// download is a .tgz and only that file in it is kept.
struct Asset {
    file: &'static str,
    url: String,
    sha256: &'static str,
    size: u64,
    member: Option<&'static str>,
}

fn assets() -> Result<Vec<Asset>, String> {
    let (ort_sha, ort_size, ort_member) = match std::env::consts::ARCH {
        "x86_64" => {
            ("bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503", 13_425_244, "onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0")
        }
        "aarch64" => {
            ("81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939", 11_167_120, "onnxruntime-linux-aarch64-1.32.0/lib/libonnxruntime.so.1.32.0")
        }
        other => {
            return Err(format!("The built-in search isn't available on {other} computers"));
        }
    };
    let ort_file = if std::env::consts::ARCH == "x86_64" { "onnxruntime-linux-x64-1.32.0.tgz" } else { "onnxruntime-linux-aarch64-1.32.0.tgz" };
    Ok(vec![
        Asset {
            file: "model.onnx",
            url: format!("{HF}/onnx/model_quint8_avx2.onnx"),
            sha256: "a6022dd8220ea6f6595562a1328ee216f4a94faa55362f2f4747c80f1e78772e",
            size: 98_247_878,
            member: None,
        },
        Asset {
            file: "tokenizer.json",
            url: format!("{HF}/tokenizer.json"),
            sha256: "4f2842d568e2724370aec203652a42ac783c7937f8347a1a2cc7506d71f1582f",
            size: 25_301_672,
            member: None,
        },
        Asset { file: "libonnxruntime.so", url: format!("{ORT}/{ort_file}"), sha256: ort_sha, size: ort_size, member: Some(ort_member) },
    ])
}

/// Where the model lives.
pub fn dir() -> PathBuf {
    glib::user_data_dir().join("rusty").join("search")
}

fn index_path() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("search-index.sqlite")
}

/// Total download size, for the settings page.
pub fn download_size() -> u64 {
    assets().map(|a| a.iter().map(|a| a.size).sum()).unwrap_or(0)
}

/// Whether every file is in place.
pub fn installed() -> bool {
    assets().is_ok_and(|a| a.iter().all(|a| dir().join(a.file).is_file()))
}

/// Bytes on disk: the model files and the cached vectors.
pub fn disk_usage() -> u64 {
    let size = |p: PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let files = assets().map(|a| a.iter().map(|a| size(dir().join(a.file))).sum()).unwrap_or(0);
    files + size(index_path())
}

/// Progress of [`install`], for the settings page to poll.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub cancel: AtomicBool,
}

/// Blocking: download, check and put in place every file that's missing.
/// `progress.done` counts bytes downloaded so far (approximately: it is
/// read from the partial files).
pub fn install(progress: &Progress) -> Result<(), String> {
    let assets = assets()?;
    let dir = dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    let mut finished = 0usize;
    for a in &assets {
        let target = dir.join(a.file);
        if target.is_file() {
            finished += a.size as usize;
            progress.done.store(finished, Ordering::Relaxed);
            continue;
        }
        let part = dir.join(format!("{}.download", a.file));
        let _ = std::fs::remove_file(&part);
        download(&a.url, &part, a.size, finished, progress).map_err(|e| format!("{e} ({})", a.file))?;
        let sum = sha256(&part)?;
        if sum != a.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("The download of {} didn't match its checksum, so it wasn't used", a.file));
        }
        match a.member {
            None => std::fs::rename(&part, &target).map_err(|e| format!("Couldn't save {}: {e}", target.display()))?,
            Some(member) => {
                let res = extract(&part, member, &target);
                let _ = std::fs::remove_file(&part);
                res?;
            }
        }
        finished += a.size as usize;
        progress.done.store(finished, Ordering::Relaxed);
    }
    Ok(())
}

/// curl in the background, reporting the partial file's size as it grows.
fn download(url: &str, to: &Path, size: u64, before: usize, progress: &Progress) -> Result<(), String> {
    let mut child = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "1800", "--proto", "=https", "--max-filesize"])
        .arg((size + 1024).to_string())
        .arg("-o")
        .arg(to)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| "curl isn't installed".to_string())?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            let _ = std::fs::remove_file(to);
            return Err(format!("Download failed: {}", err.trim().trim_start_matches("curl: ")));
        }
        if progress.cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(to);
            return Err("Download cancelled".into());
        }
        let got = std::fs::metadata(to).map(|m| m.len() as usize).unwrap_or(0);
        progress.done.store(before + got, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn sha256(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut sum = glib::Checksum::new(glib::ChecksumType::Sha256).ok_or("No SHA-256 support")?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        sum.update(&buf[..n]);
    }
    Ok(sum.string().map(|s| s.to_string()).unwrap_or_default())
}

/// Copy one file out of a .tgz.
fn extract(tgz: &Path, member: &str, to: &Path) -> Result<(), String> {
    let f = std::fs::File::open(tgz).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        if e.path().map_err(|e| e.to_string())?.to_string_lossy() != member {
            continue;
        }
        let tmp = to.with_extension("so.extract");
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        std::io::copy(&mut e, &mut out).map_err(|e| e.to_string())?;
        drop(out);
        return std::fs::rename(&tmp, to).map_err(|e| e.to_string());
    }
    Err("The ONNX Runtime download didn't contain the library".into())
}

/// Delete the model and the cached vectors.
pub fn remove() -> Result<(), String> {
    let dir = dir();
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't remove {}: {e}", dir.display()))?;
    }
    let _ = std::fs::remove_file(index_path());
    Ok(())
}

// ------------------------------------------------------------ running the model

/// The runtime can be loaded once per process, and its environment must
/// outlive every session.
static RUNTIME: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();

fn runtime() -> Result<&'static ort::environment::Environment, String> {
    RUNTIME
        .get_or_init(|| {
            let lib = dir().join("libonnxruntime.so");
            ort::init_from(&lib)
                .map_err(|e| format!("Couldn't load ONNX Runtime: {e}"))?
                .with_name("rusty")
                .build()
                .map_err(|e| format!("Couldn't start ONNX Runtime: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// A loaded model. Uses a few hundred MB of memory, so it's dropped after each
/// search.
pub struct Embedder {
    session: ort::session::Session,
    tokenizer: tokenizers::Tokenizer,
}

impl Embedder {
    pub fn load() -> Result<Self, String> {
        if !installed() {
            return Err("The built-in search isn't downloaded yet. Download it in AI Settings.".into());
        }
        let env = runtime()?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).div_ceil(2).clamp(1, 4);
        let fail = |e: &dyn std::fmt::Display| format!("Couldn't load the search model: {e}");
        let session = ort::session::Session::builder(env)
            .map_err(|e| fail(&e))?
            .with_intra_threads(threads)
            .map_err(|e| fail(&e))?
            .commit_from_file(dir().join("model.onnx"))
            .map_err(|e| fail(&e))?;
        let mut tokenizer =
            tokenizers::Tokenizer::from_file(dir().join("tokenizer.json")).map_err(|e| format!("Couldn't load the search model's tokenizer: {e}"))?;
        tokenizer.with_truncation(Some(tokenizers::TruncationParams { max_length: MAX_TOKENS, ..Default::default() })).map_err(|e| e.to_string())?;
        tokenizer.with_padding(None);
        Ok(Self { session, tokenizer })
    }

    /// Unit-length vectors for `texts`, in order.
    pub fn embed(&mut self, texts: &[String], done: &dyn Fn(usize)) -> Result<Vec<Vec<f32>>, String> {
        let mut ids: Vec<Vec<i64>> = Vec::with_capacity(texts.len());
        for t in texts {
            let enc = self.tokenizer.encode(t.as_str(), true).map_err(|e| e.to_string())?;
            ids.push(enc.get_ids().iter().map(|&i| i as i64).collect());
        }
        // Same-length texts together, so no batch needs padding.
        let mut by_len: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, t) in ids.iter().enumerate() {
            by_len.entry(t.len()).or_default().push(i);
        }
        let mut out = vec![Vec::new(); texts.len()];
        let mut count = 0;
        for (len, group) in by_len {
            for chunk in group.chunks(BATCH) {
                let n = chunk.len();
                let mut flat = Vec::with_capacity(n * len);
                for &i in chunk {
                    flat.extend_from_slice(&ids[i]);
                }
                let input = ort::value::Tensor::from_array(([n, len], flat)).map_err(|e| e.to_string())?;
                let mask = ort::value::Tensor::from_array(([n, len], vec![1i64; n * len])).map_err(|e| e.to_string())?;
                let outputs =
                    self.session.run(ort::inputs!["input_ids" => input, "attention_mask" => mask]).map_err(|e| format!("The search model failed: {e}"))?;
                let (shape, data) = outputs["last_hidden_state"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                if shape.len() != 3 || shape[2] as usize != DIM || shape[0] as usize != n {
                    return Err("The search model gave an unexpected answer".into());
                }
                let seq = shape[1] as usize;
                for (row, &i) in chunk.iter().enumerate() {
                    // The first (CLS) token stands for the whole text.
                    let start = row * seq * DIM;
                    out[i] = normalized(&data[start..start + DIM]);
                }
                count += n;
                done(count);
            }
        }
        Ok(out)
    }
}

fn normalized(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter().map(|x| x / norm).collect()
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// What the model reads for a file: its name with separators turned into
/// spaces, the folder it's in, and the start of small text files.
pub fn text_for(c: &Candidate) -> String {
    let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !c.is_dir && e.len() <= 5 => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let stem: String = stem.chars().map(|ch| if ch == '_' || ch == '-' || ch == '.' { ' ' } else { ch }).collect();
    let mut text = format!("{}{ext}", stem.split_whitespace().collect::<Vec<_>>().join(" "));
    if let Some(parent) = Path::new(&c.rel).parent().filter(|p| !p.as_os_str().is_empty()) {
        text.push_str(&format!(" (in {})", parent.to_string_lossy().replace('/', " / ")));
    }
    if matches!(c.kind, Kind::Text) && c.size > 0 && c.size < 256 * 1024 && !context::looks_secret(&name) && !c.rel.split('/').any(context::looks_secret) {
        if let Some(start) = context::text_start(&c.path) {
            let start: String = start.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push_str(": ");
            text.push_str(&start.chars().take(300).collect::<String>());
        }
    }
    text
}

// ------------------------------------------------------------ the vector cache

/// Vectors of files already read, keyed by path, size and mtime.
pub struct Index {
    db: rusqlite::Connection,
}

impl Index {
    pub fn open() -> Result<Self, String> {
        Self::open_at(&index_path())
    }

    fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = rusqlite::Connection::open(path).map_err(|e| format!("Couldn't open the search index: {e}"))?;
        // Names and excerpts of your files, as vectors: yours only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS vectors (path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL, seen INTEGER NOT NULL, v BLOB NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        let model: Option<String> = db.query_row("SELECT value FROM meta WHERE key='model'", [], |r| r.get(0)).ok();
        if model.as_deref() != Some(MODEL_ID) {
            db.execute_batch("DELETE FROM vectors;").map_err(|e| e.to_string())?;
            db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('model', ?1)", [MODEL_ID]).map_err(|e| e.to_string())?;
        }
        Ok(Self { db })
    }

    /// The cached vector of each candidate (None where missing or stale).
    /// Marks the found ones as seen now.
    pub fn lookup(&self, cands: &[Candidate]) -> Result<Vec<Option<Vec<f32>>>, String> {
        let now = now();
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(cands.len());
        {
            let mut get = tx.prepare_cached("SELECT size, mtime, seen, v FROM vectors WHERE path = ?1").map_err(|e| e.to_string())?;
            let mut touch = tx.prepare_cached("UPDATE vectors SET seen = ?2 WHERE path = ?1").map_err(|e| e.to_string())?;
            for c in cands {
                let key = c.path.to_string_lossy();
                let row: Option<(i64, i64, i64, Vec<u8>)> = get.query_row([key.as_ref()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).ok();
                let v = row.and_then(|(size, mtime, seen, blob)| {
                    if size as u64 != c.size || mtime as u64 != c.mtime || blob.len() != DIM * 4 {
                        return None;
                    }
                    if now - seen > 86_400 {
                        let _ = touch.execute(rusqlite::params![key.as_ref(), now]);
                    }
                    Some(blob.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
                });
                out.push(v);
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(out)
    }

    pub fn store(&self, items: &[(&Candidate, &Vec<f32>)]) -> Result<(), String> {
        let now = now();
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        {
            let mut put =
                tx.prepare_cached("INSERT OR REPLACE INTO vectors (path, size, mtime, seen, v) VALUES (?1, ?2, ?3, ?4, ?5)").map_err(|e| e.to_string())?;
            for (c, v) in items {
                let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
                put.execute(rusqlite::params![c.path.to_string_lossy().as_ref(), c.size as i64, c.mtime as i64, now, blob]).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Forget files not seen in a search for 90 days.
    pub fn prune(&self) {
        let _ = self.db.execute("DELETE FROM vectors WHERE seen < ?1", [now() - 90 * 86_400]);
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(rel: &str, kind: Kind) -> Candidate {
        Candidate { path: PathBuf::from("/x").join(rel), rel: rel.into(), is_dir: kind == Kind::Folder, size: 10, mtime: 5, kind }
    }

    #[test]
    fn texts_read_like_words() {
        assert_eq!(text_for(&cand("Taxes/2026/invoice_ACME-november.pdf", Kind::Pdf)), "invoice ACME november.pdf (in Taxes / 2026)");
        assert_eq!(text_for(&cand("v1.2 notes", Kind::Folder)), "v1 2 notes");
    }

    #[test]
    fn index_round_trip() {
        let path = std::env::temp_dir().join(format!("rusty-index-test-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let idx = Index::open_at(&path).unwrap();
        let a = cand("a.txt", Kind::Text);
        let mut b = cand("b.txt", Kind::Text);
        let v: Vec<f32> = (0..DIM).map(|i| i as f32).collect();
        idx.store(&[(&a, &v), (&b, &v)]).unwrap();
        b.mtime = 6; // changed since
        let got = idx.lookup(&[a, b]).unwrap();
        assert_eq!(got[0].as_ref(), Some(&v));
        assert!(got[1].is_none());
        drop(idx);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pinned_assets() {
        let a = assets().unwrap();
        assert!(a.iter().all(|a| a.sha256.len() == 64 && a.url.starts_with("https://")));
        assert!(download_size() > 100_000_000);
    }

    /// Needs the downloaded model: `cargo test -- --ignored embeds_by_meaning --nocapture`.
    #[test]
    #[ignore]
    fn embeds_by_meaning() {
        let mut e = Embedder::load().unwrap();
        let texts: Vec<String> = ["PDFs about invoices", "invoice ACME november.pdf (in Taxes)", "beach holiday.jpg (in Photos / 2025)", "beach holiday photo"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let v = e.embed(&texts, &|_| {}).unwrap();
        let alone = e.embed(&texts[3..], &|_| {}).unwrap();
        eprintln!("invoice {:.3} beach {:.3}", dot(&v[0], &v[1]), dot(&v[0], &v[2]));
        assert!(dot(&v[0], &v[1]) > dot(&v[0], &v[2]));
        assert!(dot(&v[3], &v[2]) > dot(&v[3], &v[1]));
        assert!(dot(&v[3], &alone[0]) > 0.9999);
    }
}
