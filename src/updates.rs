//! "Check for Updates": compare this build with the latest GitHub release.
//!
//! Uses the system `curl` (present on practically every XFCE install) so
//! Rusty doesn't need its own HTTP/TLS stack.

use std::process::Command;

pub const REPO: &str = "zelder-bit/rusty";
pub const RELEASES_URL: &str = "https://github.com/zelder-bit/rusty/releases";

#[derive(Debug, PartialEq)]
pub enum Check {
    /// A newer release exists: (version, release page URL).
    Newer(String, String),
    UpToDate,
    NoReleases,
    Failed(String),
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
        let err = String::from_utf8_lossy(&out.stderr);
        return Check::Failed(err.trim().trim_start_matches("curl: ").to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
    match code.trim() {
        "200" => parse(body, env!("CARGO_PKG_VERSION")),
        "404" => Check::NoReleases,
        other => Check::Failed(format!("GitHub answered with HTTP {other}")),
    }
}

fn parse(json: &str, current: &str) -> Check {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Check::Failed("GitHub sent an unexpected reply".into());
    };
    let Some(tag) = v["tag_name"].as_str() else { return Check::Failed("The release has no version".into()) };
    let page = v["html_url"].as_str().unwrap_or(RELEASES_URL).to_string();
    let latest = tag.trim_start_matches('v');
    if version_key(latest) > version_key(current) { Check::Newer(latest.to_string(), page) } else { Check::UpToDate }
}

/// "0.1.10" → [0, 1, 10]; anything after a '-' or '+' is ignored.
fn version_key(v: &str) -> Vec<u64> {
    v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        let rel = |t: &str| format!(r#"{{"tag_name":"{t}","html_url":"https://x/r"}}"#);
        assert_eq!(parse(&rel("v0.1.2"), "0.1.1"), Check::Newer("0.1.2".into(), "https://x/r".into()));
        assert_eq!(parse(&rel("v0.1.10"), "0.1.9"), Check::Newer("0.1.10".into(), "https://x/r".into()));
        assert_eq!(parse(&rel("v0.1.1"), "0.1.1"), Check::UpToDate);
        assert_eq!(parse(&rel("0.1.0"), "0.1.1"), Check::UpToDate);
        assert!(matches!(parse("nope", "0.1.1"), Check::Failed(_)));
    }
}
