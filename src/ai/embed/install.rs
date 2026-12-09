//! Downloading the model, its tokenizer and ONNX Runtime, pinned by
//! revision/tag and SHA-256.

use super::{dir, index_path};
use crate::net::{self, Progress};
use std::path::Path;
use std::sync::atomic::Ordering;

const HF: &str = "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883";
const ORT: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0";

/// One file to fetch, saved as `file` in [`dir`]. A `member` means the
/// download is a .tgz and only that file in it is kept.
struct Asset {
    file: &'static str,
    url: String,
    sha256: &'static str,
    size: u64,
    member: Option<&'static str>,
}

/// ONNX Runtime's release file for this CPU: (archive, its SHA-256, size, the library inside).
fn runtime_archive() -> Result<(&'static str, &'static str, u64, &'static str), String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok((
            "onnxruntime-linux-x64-1.32.0.tgz",
            "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
            13_425_244,
            "onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0",
        )),
        "aarch64" => Ok((
            "onnxruntime-linux-aarch64-1.32.0.tgz",
            "81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939",
            11_167_120,
            "onnxruntime-linux-aarch64-1.32.0/lib/libonnxruntime.so.1.32.0",
        )),
        other => Err(format!("The built-in search isn't available on {other} computers.")),
    }
}

fn assets() -> Result<Vec<Asset>, String> {
    let (archive, sha256, size, member) = runtime_archive()?;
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
        Asset { file: "libonnxruntime.so", url: format!("{ORT}/{archive}"), sha256, size, member: Some(member) },
    ])
}

/// Total download size, or why this computer can't have it.
pub fn download_size() -> Result<u64, String> {
    Ok(assets()?.iter().map(|a| a.size).sum())
}

/// Whether every file is in place (never on a computer that can't have them).
pub fn installed() -> bool {
    assets().is_ok_and(|a| a.iter().all(|a| dir().join(a.file).is_file()))
}

/// Bytes on disk: the model files and the cached vectors.
pub fn disk_usage() -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let files: u64 = ["model.onnx", "tokenizer.json", "libonnxruntime.so"].iter().map(|f| size(&dir().join(f))).sum();
    files + size(&index_path())
}

/// Blocking: download, check and put in place every file that's missing.
/// `progress.done` counts bytes; setting `progress.cancel` stops it.
pub fn install(progress: &Progress) -> Result<(), String> {
    let assets = assets()?;
    let dir = dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    progress.total.store(assets.iter().map(|a| a.size as usize).sum(), Ordering::Relaxed);
    let mut finished = 0usize;
    for a in &assets {
        let target = dir.join(a.file);
        if !target.is_file() {
            let part = dir.join(format!("{}.download", a.file));
            let _ = std::fs::remove_file(&part);
            net::download(&a.url, &part, Some(a.size), Some(progress)).map_err(|e| format!("{e} ({})", a.file))?;
            let sum = net::sha256_file(&part);
            if sum.as_deref() != Ok(a.sha256) {
                let _ = std::fs::remove_file(&part);
                return Err(format!("The download of {} didn't match its checksum, so it wasn't used.", a.file));
            }
            let res = match a.member {
                None => std::fs::rename(&part, &target).map_err(|e| e.to_string()),
                Some(member) => extract(&part, member, &target),
            };
            let _ = std::fs::remove_file(&part);
            res.map_err(|e| format!("Couldn't save {}: {e}", target.display()))?;
        }
        finished += a.size as usize;
        progress.done.store(finished, Ordering::Relaxed);
    }
    Ok(())
}

/// Copy the file `member` out of the .tgz `archive` to `to` (via a temporary
/// file next to it, so `to` only ever holds the whole file).
fn extract(archive: &Path, member: &str, to: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        if e.path().map_err(|e| e.to_string())?.to_string_lossy() != member {
            continue;
        }
        let mut tmp = to.as_os_str().to_owned();
        tmp.push(".extract");
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let copied = std::io::copy(&mut e, &mut out).map_err(|e| e.to_string());
        drop(out);
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return std::fs::rename(&tmp, to).map_err(|e| e.to_string());
    }
    Err(format!("{member} isn't in the download"))
}

/// Delete the model and the cached vectors.
pub fn remove() -> Result<(), String> {
    let dir = dir();
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't remove {}: {e}", dir.display()))?;
    }
    let _ = std::fs::remove_file(index_path());
    for ext in ["-wal", "-shm"] {
        let mut p = index_path().into_os_string();
        p.push(ext);
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_assets() {
        let a = assets().unwrap();
        assert!(a.iter().all(|a| a.sha256.len() == 64 && a.url.starts_with("https://")));
        assert!(download_size().unwrap() > 100_000_000);
    }

    #[test]
    fn extracts_one_member() {
        let d = std::env::temp_dir().join(format!("rusty-extract-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let tgz = d.join("a.tgz");
        {
            let gz = flate2::write::GzEncoder::new(std::fs::File::create(&tgz).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            for (name, body) in [("top/lib/other", "x"), ("top/lib/lib.so", "library")] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                b.append_data(&mut h, name, body.as_bytes()).unwrap();
            }
            b.into_inner().unwrap().finish().unwrap();
        }
        extract(&tgz, "top/lib/lib.so", &d.join("lib.so")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("lib.so")).unwrap(), "library");
        assert!(extract(&tgz, "nope", &d.join("x")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
