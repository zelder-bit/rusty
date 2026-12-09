//! Downloads with the system `curl`, and file checksums. Shared by the
//! updater and the built-in search's installer.

use gtk::glib;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Progress of a long job that runs off the UI thread, and a way to stop it.
#[derive(Default)]
pub struct Progress {
    /// Units done so far (bytes, names read, …).
    pub done: AtomicUsize,
    /// Units in total, if known (0 = not yet).
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Blocking: fetch an https `url` to `to`, at most `max_bytes` if given.
/// With `progress`, adds the bytes received to `progress.done` (starting from
/// its value at the call) and stops when `progress.cancel` is set. A failed or
/// stopped download leaves no file behind.
pub fn download(url: &str, to: &Path, max_bytes: Option<u64>, progress: Option<&Progress>) -> Result<(), String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--proto", "=https", "--max-time", "1800"]);
    if let Some(max) = max_bytes {
        cmd.arg("--max-filesize").arg(max.to_string());
    }
    let mut child = cmd
        .arg("-o")
        .arg(to)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "curl isn't installed".to_string())?;
    let before = progress.map(|p| p.done.load(Ordering::Relaxed)).unwrap_or(0);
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
        if let Some(p) = progress {
            if p.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(to);
                return Err("Download stopped".into());
            }
            let got = std::fs::metadata(to).map(|m| m.len() as usize).unwrap_or(0);
            p.done.store(before + got, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Lower-case hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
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

#[cfg(test)]
mod tests {
    #[test]
    fn sha256_of_a_file() {
        let p = std::env::temp_dir().join(format!("rusty-sha-test-{}", std::process::id()));
        std::fs::write(&p, "abc").unwrap();
        assert_eq!(super::sha256_file(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        std::fs::remove_file(&p).unwrap();
    }
}
