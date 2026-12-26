//! Running files: AppImages, programs and scripts, and what stops them.

use gtk::glib;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// What running a file means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Runs {
    AppImage,
    Program,
    /// Text first: opening one shows it, running it is a separate choice.
    Script,
}

const SCRIPTS: &[&str] = &["x-shellscript", "x-python", "x-perl", "x-ruby"];

/// Whether a file with this name and content type is something to run.
pub fn runs(name: &str, ctype: &str) -> Option<Runs> {
    let lower = name.to_lowercase();
    // AppImages of the older kind are disk images, and say so.
    if matches!(ctype, "application/vnd.appimage" | "application/x-iso9660-appimage") || lower.ends_with(".appimage") {
        return Some(Runs::AppImage);
    }
    match ctype {
        "application/x-executable" | "application/x-pie-executable" => Some(Runs::Program),
        // Many programs are detected as shared libraries. Real ones are named so.
        "application/x-sharedlib" if !lower.ends_with(".so") && !lower.contains(".so.") => Some(Runs::Program),
        _ if SCRIPTS.iter().any(|s| ctype.contains(s)) => Some(Runs::Script),
        _ => None,
    }
}

/// Set a file's permission bits, and check that they stuck: some drives
/// (FAT, some network shares) accept the change and ignore it.
pub fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => format!("Couldn't change “{name}”: only its owner can"),
        _ => format!("Couldn't change “{name}”: {e}"),
    })?;
    let now = fs::metadata(path).map_err(|e| format!("{name}: {e}"))?.permissions().mode();
    if now & 0o777 != mode & 0o777 {
        return Err(format!("The drive “{name}” is on doesn't keep permissions"));
    }
    Ok(())
}

/// `mode` with running allowed for everyone who can read the file.
pub fn with_run(mode: u32) -> u32 {
    mode | (mode & 0o444) >> 2
}

/// Allow a file to run as a program.
pub fn allow(path: &Path) -> Result<(), String> {
    let mode = fs::metadata(path).map_err(|e| e.to_string())?.permissions().mode();
    set_mode(path, with_run(mode & 0o7777))
}

/// Run a program in its own folder, apart from Rusty: closing Rusty, or
/// Ctrl+C in the terminal it was started from, leaves the program running.
pub fn start(path: &Path, kind: Runs) -> Result<Child, String> {
    let mut c = Command::new(path);
    c.stdin(Stdio::null()).process_group(0);
    if let Some(dir) = path.parent() {
        c.current_dir(dir);
    }
    if kind == Runs::AppImage && !can_mount(path) {
        // Unpacks itself to a temporary folder instead. Slower to start, but it starts.
        c.env("APPIMAGE_EXTRACT_AND_RUN", "1");
    }
    c.spawn().map_err(|e| problem(path, &e))
}

/// Why a program that's allowed to run didn't start.
fn problem(path: &Path, e: &std::io::Error) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let why = match e.kind() {
        ErrorKind::PermissionDenied => "the drive it's on doesn't allow running programs".into(),
        ErrorKind::ExecutableFileBusy => "it's still being written (is it downloading?)".into(),
        // The file is there, so it's what its first line or header asks for that isn't.
        ErrorKind::NotFound if path.exists() => "the program it needs to run isn't installed".into(),
        _ if e.raw_os_error() == Some(8) => "it isn't a program for this computer (wrong type, or an incomplete download)".into(),
        _ => e.to_string(),
    };
    format!("Couldn't run “{name}”: {why}")
}

/// Whether an AppImage can mount itself, which is how they normally start.
fn can_mount(path: &Path) -> bool {
    let fusermount = ["fusermount3", "fusermount"].iter().any(|p| glib::find_program_in_path(p).is_some());
    Path::new("/dev/fuse").exists() && fusermount && (!needs_libfuse2(path) || has_libfuse2())
}

/// AppImages made before 2023 or so load libfuse 2, which newer systems
/// don't come with. Its name is in the first 200 KB, the part that starts them.
fn needs_libfuse2(path: &Path) -> bool {
    let mut head = vec![];
    let read = fs::File::open(path).and_then(|f| f.take(256 * 1024).read_to_end(&mut head));
    let name = b"libfuse.so.2";
    read.is_ok() && head.windows(name.len()).any(|w| w == name)
}

fn has_libfuse2() -> bool {
    let arch = std::env::consts::ARCH;
    ["/lib", "/lib64", "/usr/lib", "/usr/lib64", "/usr/local/lib"]
        .iter()
        .flat_map(|d| [PathBuf::from(d), PathBuf::from(format!("{d}/{arch}-linux-gnu"))])
        .any(|d| d.join("libfuse.so.2").exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_runs() {
        assert_eq!(runs("Krita.AppImage", "application/vnd.appimage"), Some(Runs::AppImage));
        assert_eq!(runs("krita.appimage", "application/octet-stream"), Some(Runs::AppImage));
        assert_eq!(runs("rusty", "application/x-sharedlib"), Some(Runs::Program));
        assert_eq!(runs("libfoo.so", "application/x-sharedlib"), None);
        assert_eq!(runs("libfoo.so.1.2", "application/x-sharedlib"), None);
        assert_eq!(runs("install.sh", "application/x-shellscript"), Some(Runs::Script));
        assert_eq!(runs("tool", "text/x-python3"), Some(Runs::Script));
        assert_eq!(runs("notes.txt", "text/plain"), None);
    }

    #[test]
    fn running_is_for_those_who_can_read() {
        assert_eq!(with_run(0o644), 0o755);
        assert_eq!(with_run(0o600), 0o700);
        assert_eq!(with_run(0o640), 0o750);
    }

    #[test]
    fn runs_and_explains() {
        let dir = std::env::temp_dir().join(format!("rusty-launch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, text: &str| {
            let p = dir.join(name);
            fs::write(&p, text).unwrap();
            p
        };

        let script = file("a b.sh", "#!/bin/sh\npwd > where\n");
        assert!(start(&script, Runs::Script).unwrap_err().contains("doesn't allow"));
        allow(&script).unwrap();
        assert!(start(&script, Runs::Script).unwrap().wait().unwrap().success());
        assert_eq!(fs::read_to_string(dir.join("where")).unwrap().trim(), dir.canonicalize().unwrap().to_str().unwrap());

        // Not handed to a shell, which would run it line by line.
        let page = file("Broken.AppImage", "touch ran\n");
        allow(&page).unwrap();
        assert!(start(&page, Runs::AppImage).unwrap_err().contains("incomplete download"));
        assert!(!dir.join("ran").exists());

        let missing = file("tool", "#!/no/such/program\n");
        allow(&missing).unwrap();
        assert!(start(&missing, Runs::Script).unwrap_err().contains("isn't installed"));

        assert!(needs_libfuse2(&file("old", "\0\0dlopen libfuse.so.2\0")));
        assert!(!needs_libfuse2(&file("new", "\0\0libfuse, licensed under\0")));
        fs::remove_dir_all(&dir).unwrap();
    }
}
