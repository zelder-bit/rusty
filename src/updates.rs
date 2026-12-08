//! Updates: compare this build with the latest GitHub release, and install it.
//!
//! Installing downloads the release's prebuilt tarball for this CPU when
//! there is one (built by .github/workflows/release.yml), or the release's
//! source tarball otherwise, and runs the `install.sh` inside it with the
//! same prefix Rusty is installed under. No git clone is needed.
//!
//! Uses the system `curl`, `tar` and `sha256sum` (present on practically every
//! XFCE install) so Rusty doesn't need its own HTTP/TLS stack.

use gtk::glib;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const REPO: &str = "zelder-bit/rusty";
pub const RELEASES_URL: &str = "https://github.com/zelder-bit/rusty/releases";

/// How often the automatic check may run.
pub const AUTO_CHECK_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, PartialEq, Clone)]
pub struct Release {
    pub version: String,
    /// Release page (what's new).
    pub page: String,
    /// Prebuilt tarball for this CPU, and its .sha256 file.
    pub binary: Option<(String, String)>,
    /// GitHub's source tarball of the tag.
    pub source: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Check {
    Newer(Release),
    UpToDate,
    NoReleases,
    Failed(String),
}

/// Name of the prebuilt release asset for this CPU, e.g. `rusty-0.1.4-x86_64-linux.tar.gz`.
pub fn asset_name(version: &str) -> String {
    format!("rusty-{version}-{}-linux.tar.gz", std::env::consts::ARCH)
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Blocking: run off the UI thread.
pub fn check() -> Check {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = Command::new("curl")
        .args(["-sSL", "--max-time", "15", "-H", "Accept: application/vnd.github+json"])
        .args(["-w", "\n%{http_code}", &url])
        .output();
    let out = match out {
        Ok(o) => o,
        Err(_) => return Check::Failed("curl isn't installed".into()),
    };
    if !out.status.success() {
        return Check::Failed(curl_error(&out.stderr));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
    match code.trim() {
        "200" => parse(body, env!("CARGO_PKG_VERSION")),
        "404" => Check::NoReleases,
        other => Check::Failed(format!("GitHub answered with HTTP {other}")),
    }
}

fn curl_error(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr).trim().trim_start_matches("curl: ").to_string()
}

fn parse(json: &str, current: &str) -> Check {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Check::Failed("GitHub sent an unexpected reply".into());
    };
    let Some(tag) = v["tag_name"].as_str() else { return Check::Failed("The release has no version".into()) };
    let latest = tag.trim_start_matches('v');
    if version_key(latest) <= version_key(current) {
        return Check::UpToDate;
    }
    let assets = v["assets"].as_array().map(Vec::as_slice).unwrap_or_default();
    let url_of = |name: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(name))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(str::to_string)
    };
    let name = asset_name(latest);
    let binary = url_of(&name).zip(url_of(&format!("{name}.sha256")));
    Check::Newer(Release {
        version: latest.to_string(),
        page: v["html_url"].as_str().unwrap_or(RELEASES_URL).to_string(),
        binary,
        source: v["tarball_url"].as_str().map(str::to_string),
    })
}

/// "0.1.10" → [0, 1, 10]; anything after a '-' or '+' is ignored.
fn version_key(v: &str) -> Vec<u64> {
    v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Where this copy of Rusty is installed: the binary's path, and the prefix
/// (`~/.local` for `~/.local/bin/rusty`).
pub fn installed_at() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    // Linux appends " (deleted)" once the running binary has been replaced.
    let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
    let bin_dir = exe.parent()?;
    if bin_dir.file_name()? != "bin" {
        return None; // e.g. running from target/release
    }
    Some((exe.clone(), bin_dir.parent()?.to_path_buf()))
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rusty-update-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// `PATH` plus the usual cargo location, which apps started from the XFCE
/// menu often don't have.
fn build_path() -> String {
    let mut path = std::env::var("PATH").unwrap_or_default();
    let cargo = glib::home_dir().join(".cargo").join("bin");
    if cargo.is_dir() {
        path = format!("{}:{path}", cargo.display());
    }
    path
}

fn has_cargo(path: &str) -> bool {
    path.split(':').any(|d| Path::new(d).join("cargo").is_file())
}

fn run(cmd: &mut Command, what: &str) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("Couldn't run {what}: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let mut err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if err.is_empty() {
        err = String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    // The last few lines say what went wrong.
    let tail: Vec<&str> = err.lines().rev().take(4).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!("{what} failed: {}", tail.join("\n")))
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "600", "-o"])
        .arg(to)
        .arg(url)
        .output()
        .map_err(|_| "curl isn't installed".to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("Download failed: {}", curl_error(&out.stderr))) }
}

/// Blocking: download `rel` and install it over this copy. Returns the
/// path of the installed binary.
pub fn install(rel: &Release) -> Result<PathBuf, String> {
    let Some((exe, prefix)) = installed_at() else {
        return Err("This copy of Rusty isn't installed (it isn't in a bin folder), so it can't update itself.".into());
    };
    if !writable(exe.parent().unwrap_or(&prefix)) {
        return Err(format!(
            "Rusty is installed in {}, which needs administrator rights. Download the release and run `sudo PREFIX={} ./install.sh`.",
            prefix.display(),
            prefix.display()
        ));
    }
    let path = build_path();
    let work = glib::user_cache_dir().join("rusty").join("update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("Couldn't make {}: {e}", work.display()))?;
    let tarball = work.join("rusty.tar.gz");

    if let Some((url, sha_url)) = &rel.binary {
        download(url, &tarball)?;
        let sums = work.join("rusty.tar.gz.sha256");
        download(sha_url, &sums)?;
        let expected = std::fs::read_to_string(&sums).unwrap_or_default();
        let expected = expected.split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = run(Command::new("sha256sum").arg(&tarball), "sha256sum")?;
        let actual = actual.split_whitespace().next().unwrap_or("").to_lowercase();
        if expected.len() != 64 || expected != actual {
            return Err("The download didn't match its checksum, so it wasn't installed.".into());
        }
    } else if let Some(url) = &rel.source {
        // No prebuilt binary for this CPU (or the release predates them):
        // build from the source tarball, like a git checkout would.
        if !has_cargo(&path) {
            return Err("This release has no prebuilt download for your computer, and Rust isn't installed to build it. \
                 Install Rust from https://rustup.rs and try again."
                .into());
        }
        download(url, &tarball)?;
    } else {
        return Err("The release has nothing to download.".into());
    }

    let src = work.join("src");
    std::fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    run(Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&src), "Unpacking")?;
    // Both kinds of tarball hold a single top-level folder.
    let top = std::fs::read_dir(&src)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("install.sh").is_file())
        .ok_or("The download has no install.sh")?;

    run(
        Command::new("bash")
            .arg(top.join("install.sh"))
            .current_dir(&top)
            .env("PREFIX", &prefix)
            .env("PATH", &path)
            .env("CARGO_TARGET_DIR", work.join("target")),
        "Installing",
    )?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str) -> String {
        let name = asset_name(tag.trim_start_matches('v'));
        format!(
            r#"{{"tag_name":"{tag}","html_url":"https://x/r","tarball_url":"https://x/src",
                "assets":[{{"name":"{name}","browser_download_url":"https://x/bin"}},
                          {{"name":"{name}.sha256","browser_download_url":"https://x/sum"}}]}}"#
        )
    }

    #[test]
    fn compares_versions() {
        let newer = |c: Check| matches!(c, Check::Newer(_));
        assert!(newer(parse(&rel("v0.1.2"), "0.1.1")));
        assert!(newer(parse(&rel("v0.1.10"), "0.1.9")));
        assert_eq!(parse(&rel("v0.1.1"), "0.1.1"), Check::UpToDate);
        assert_eq!(parse(&rel("0.1.0"), "0.1.1"), Check::UpToDate);
        assert!(matches!(parse("nope", "0.1.1"), Check::Failed(_)));
    }

    #[test]
    fn finds_downloads() {
        let Check::Newer(r) = parse(&rel("v0.2.0"), "0.1.3") else { panic!() };
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.page, "https://x/r");
        assert_eq!(r.binary, Some(("https://x/bin".into(), "https://x/sum".into())));
        assert_eq!(r.source.as_deref(), Some("https://x/src"));

        // A release without assets (like 0.1.3) still offers the source.
        let Check::Newer(r) = parse(r#"{"tag_name":"v0.2.0","tarball_url":"https://x/src"}"#, "0.1.3") else { panic!() };
        assert_eq!(r.binary, None);
        assert_eq!(r.page, RELEASES_URL);
        assert_eq!(r.source.as_deref(), Some("https://x/src"));
    }
}
