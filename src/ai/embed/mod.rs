//! The built-in, offline search model: a small multilingual embedding model
//! (IBM Granite Embedding 97M R2, int8, Apache-2.0) run with ONNX Runtime.
//!
//! - [`install`]: nothing ships with Rusty. AI Settings downloads three pinned
//!   files into `~/.local/share/rusty/search/`, checking each one's SHA-256
//!   before it's moved into place.
//! - [`model`]: ONNX Runtime is loaded with `dlopen` the first time a search
//!   needs it, so Rusty starts and runs the same without it.
//! - [`index`]: vectors of files already read, cached in `~/.cache/rusty/`.
//!
//! [`vectors`] ties them together for the search.

pub mod index;
pub mod install;
pub mod model;

use super::context;
use super::search::Candidate;
use crate::fileops::Kind;
use crate::net::Progress;
use gtk::glib;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

pub use install::installed;

/// Vector size of the model.
pub const DIM: usize = 384;
/// Stored with the cached vectors; a different model (or a different way of
/// turning files into text) clears them.
pub const MODEL_ID: &str = "granite-embedding-97m-multilingual-r2@d0638e6/quint8_avx2/text-v2";
/// Names embedded between cache writes, so a stopped search keeps its work.
const SLICE: usize = 256;

/// Where the model lives.
pub fn dir() -> PathBuf {
    glib::user_data_dir().join("rusty").join("search")
}

pub fn index_path() -> PathBuf {
    glib::user_cache_dir().join("rusty").join("search-index.sqlite")
}

/// What the model reads for a file. Depends on the file alone (never on the
/// folder being searched), so one cached vector serves every search: its
/// name with separators turned into spaces, the name of the folder it's in,
/// and the start of small text files.
pub fn text_for(c: &Candidate) -> String {
    let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !c.is_dir && e.len() <= 5 => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let stem: String = stem.chars().map(|ch| if matches!(ch, '_' | '-' | '.') { ' ' } else { ch }).collect();
    let mut text = format!("{}{ext}", stem.split_whitespace().collect::<Vec<_>>().join(" "));
    if let Some(parent) = c.path.parent().and_then(|p| p.file_name()) {
        text.push_str(&format!(" (in {})", parent.to_string_lossy()));
    }
    let secret = c.path.iter().any(|p| context::looks_secret(&p.to_string_lossy()));
    if c.kind == Kind::Text && c.size > 0 && c.size < 256 * 1024 && !secret {
        if let Some(start) = context::text_start(&c.path) {
            let start: String = start.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push_str(": ");
            text.push_str(&start.chars().take(300).collect::<String>());
        }
    }
    text
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Blocking: the vector of `query` and of every candidate, from the cache
/// where it's current and from the model otherwise. `progress` counts the
/// names read by the model; setting its `cancel` stops between slices (what
/// was read so far stays cached).
pub fn vectors(query: &str, cands: &[Candidate], progress: &Progress) -> Result<(Vec<f32>, Vec<Vec<f32>>), String> {
    let index = index::Index::open()?;
    let cached = index.lookup(cands)?;
    let missing: Vec<usize> = (0..cands.len()).filter(|&i| cached[i].is_none()).collect();
    let mut model = model::Embedder::load()?;
    let q = model.embed(query)?;
    progress.total.store(missing.len(), Ordering::Relaxed);
    let mut out = cached;
    for part in missing.chunks(SLICE) {
        if progress.cancelled() {
            return Err("Search stopped. The names read so far are saved, so the next search picks up from there.".into());
        }
        let mut got = Vec::with_capacity(part.len());
        for &i in part {
            got.push(model.embed(&text_for(&cands[i]))?);
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
        let pairs: Vec<(&Candidate, &Vec<f32>)> = part.iter().map(|&i| &cands[i]).zip(got.iter()).collect();
        index.store(&pairs)?;
        for (&i, v) in part.iter().zip(got) {
            out[i] = Some(v);
        }
    }
    drop(model);
    index.mark_seen(cands);
    index.prune();
    let vectors = out.into_iter().collect::<Option<Vec<_>>>().ok_or("The search lost track of a file")?;
    Ok((q, vectors))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(path: &str, kind: Kind) -> Candidate {
        Candidate { path: PathBuf::from(path), rel: String::new(), is_dir: kind == Kind::Folder, size: 10, mtime: 5, kind }
    }

    #[test]
    fn texts_read_like_words() {
        assert_eq!(text_for(&cand("/home/a/Taxes/2026/invoice_ACME-november.pdf", Kind::Pdf)), "invoice ACME november.pdf (in 2026)");
        assert_eq!(text_for(&cand("/home/a/v1.2 notes", Kind::Folder)), "v1 2 notes (in a)");
    }

    /// Needs the downloaded model: `cargo test -- --ignored embeds_by_meaning --nocapture`.
    #[test]
    #[ignore]
    fn embeds_by_meaning() {
        let mut e = model::Embedder::load().unwrap();
        let v: Vec<Vec<f32>> = ["PDFs about invoices", "invoice ACME november.pdf (in Taxes)", "beach holiday.jpg (in Photos)", "beach holiday photo"]
            .iter()
            .map(|t| e.embed(t).unwrap())
            .collect();
        eprintln!("invoice {:.3} beach {:.3}", dot(&v[0], &v[1]), dot(&v[0], &v[2]));
        assert!(dot(&v[0], &v[1]) > dot(&v[0], &v[2]));
        assert!(dot(&v[3], &v[2]) > dot(&v[3], &v[1]));
        // The same text gives the same vector, whatever ran before it.
        assert!(dot(&v[3], &e.embed("beach holiday photo").unwrap()) > 0.9999);
    }
}
