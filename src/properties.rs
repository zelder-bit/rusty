//! What the Properties window shows and changes: a file's details, its
//! permissions, and how much a folder holds. No widgets here.

use gtk::{gio, prelude::*};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Details that a folder listing doesn't have. Anything a location can't
/// tell (network shares, the Trash) is empty or 0.
#[derive(Default)]
pub struct Details {
    pub accessed: u64,
    pub created: u64,
    pub link_target: Option<String>,
    pub mode: Option<u32>,
    pub owner: String,
    pub group: String,
    /// Whether this user may change the permissions.
    pub is_owner: bool,
    /// Free and total bytes on the drive.
    pub drive: Option<(u64, u64)>,
}

/// Read them. Blocking.
pub fn read(uri: &str) -> Details {
    let file = gio::File::for_uri(uri);
    let query = |attrs: &str, flags| file.query_info(attrs, flags, gio::Cancellable::NONE).ok();
    let link_target = query("standard::symlink-target", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS)
        .and_then(|i| i.attribute_as_string("standard::symlink-target"))
        .map(String::from);
    let drive = file.query_filesystem_info("filesystem::free,filesystem::size", gio::Cancellable::NONE).ok().and_then(|i| {
        let size = i.attribute_uint64("filesystem::size");
        (size > 0).then(|| (i.attribute_uint64("filesystem::free"), size))
    });
    let Some(info) = query("time::access,time::created,unix::mode,unix::uid,owner::user,owner::group", gio::FileQueryInfoFlags::NONE)
    else {
        return Details { link_target, drive, ..Default::default() };
    };
    let text = |a: &str| info.attribute_as_string(a).map(String::from).unwrap_or_default();
    // This process belongs to whoever runs it.
    let me = fs::metadata("/proc/self").map(|m| m.uid()).ok();
    Details {
        accessed: info.attribute_uint64("time::access"),
        created: info.attribute_uint64("time::created"),
        link_target,
        mode: info.has_attribute("unix::mode").then(|| info.attribute_uint32("unix::mode") & 0o7777),
        owner: text("owner::user"),
        group: text("owner::group"),
        is_owner: me == Some(0) || (info.has_attribute("unix::uid") && me == Some(info.attribute_uint32("unix::uid"))),
        drive,
    }
}

// ---------- permissions ----------

/// What the owner, the group or everyone else may do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Edit,
    View,
    Nothing,
}

impl Access {
    pub const ALL: [Access; 3] = [Access::Edit, Access::View, Access::Nothing];

    pub fn label(self) -> &'static str {
        match self {
            Access::Edit => "Can view and change",
            Access::View => "Can view",
            Access::Nothing => "No access",
        }
    }
}

/// How far to shift a mode for the owner's, the group's and the others' bits.
pub const CLASSES: [(&str, u32); 3] = [("Owner", 6), ("Group", 3), ("Others", 0)];

/// What `mode` allows one class; None for a combination without a name, such
/// as write-only, or a folder that can be listed but not entered.
pub fn access(mode: u32, shift: u32, is_dir: bool) -> Option<Access> {
    match ((mode >> shift) & 7, is_dir) {
        (7, true) | (6 | 7, false) => Some(Access::Edit),
        (5, true) | (4 | 5, false) => Some(Access::View),
        (0, _) | (1, false) => Some(Access::Nothing),
        _ => None,
    }
}

/// Whether a file may be run by anyone.
pub fn can_run(mode: u32) -> bool {
    mode & 0o111 != 0
}

/// `mode` with the changes made; None leaves that part as it was. Folders
/// that can be viewed can also be entered, and `run` is only for files.
pub fn change(mode: u32, wanted: [Option<Access>; 3], run: Option<bool>, is_dir: bool) -> u32 {
    let runs = is_dir || run.unwrap_or(can_run(mode));
    let mut out = mode;
    for ((_, shift), want) in CLASSES.into_iter().zip(wanted) {
        let mut bits = (out >> shift) & 7;
        if let Some(a) = want {
            bits = match a {
                Access::Edit => 6,
                Access::View => 4,
                Access::Nothing => 0,
            };
        } else if is_dir || run.is_none() {
            continue;
        }
        bits = if runs && bits & 4 != 0 { bits | 1 } else { bits & 6 };
        out = out & !(7 << shift) | bits << shift;
    }
    out
}

/// "rwxr-xr-x (755)"
pub fn mode_text(mode: u32) -> String {
    let bits: String = (0..9).map(|i| if mode & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' }).collect();
    format!("{bits} ({mode:03o})")
}

// ---------- what a folder holds ----------

/// A running count, filled on a worker thread and read from the window.
#[derive(Default)]
pub struct Tally {
    pub files: AtomicU64,
    pub folders: AtomicU64,
    pub bytes: AtomicU64,
    /// Folders that couldn't be read.
    pub unread: AtomicU64,
    pub done: AtomicBool,
    pub stop: AtomicBool,
}

/// Count everything inside `roots`. Links aren't followed, and other drives
/// mounted inside (or /proc, when looking at /) aren't counted.
pub fn count(roots: Vec<PathBuf>, tally: &Tally) {
    for root in roots {
        let Ok(meta) = fs::metadata(&root) else { continue };
        let drive = meta.dev();
        let mut todo = vec![root];
        while let Some(dir) = todo.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                tally.unread.fetch_add(1, Relaxed);
                continue;
            };
            for e in entries.flatten() {
                if tally.stop.load(Relaxed) {
                    return;
                }
                let Ok(m) = e.metadata() else { continue };
                if m.is_dir() {
                    tally.folders.fetch_add(1, Relaxed);
                    if m.dev() == drive {
                        todo.push(e.path());
                    }
                } else {
                    tally.files.fetch_add(1, Relaxed);
                    tally.bytes.fetch_add(m.len(), Relaxed);
                }
            }
        }
    }
    tally.done.store(true, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_what_was_asked() {
        let none = [None; 3];
        assert_eq!(change(0o644, none, None, false), 0o644);
        assert_eq!(change(0o644, none, Some(true), false), 0o755);
        assert_eq!(change(0o755, none, Some(false), false), 0o644);
        assert_eq!(change(0o600, none, Some(true), false), 0o700);
        // Giving others access to a program lets them run it; taking it away stops that too.
        assert_eq!(change(0o700, [None, None, Some(Access::View)], None, false), 0o705);
        assert_eq!(change(0o755, [None, None, Some(Access::Nothing)], None, false), 0o750);
        assert_eq!(change(0o644, [None, Some(Access::Edit), None], None, false), 0o664);
        // Folders, and the special bits above the nine.
        assert_eq!(change(0o1755, [None, Some(Access::Edit), Some(Access::Nothing)], None, true), 0o1770);
        assert_eq!(change(0o711, [None, Some(Access::View), None], None, true), 0o751);
    }

    #[test]
    fn names_what_a_mode_allows() {
        assert_eq!(access(0o754, 6, false), Some(Access::Edit));
        assert_eq!(access(0o754, 3, false), Some(Access::View));
        assert_eq!(access(0o750, 0, true), Some(Access::Nothing));
        assert_eq!(access(0o754, 0, true), None, "can be listed but not entered");
        assert_eq!(access(0o200, 6, false), None);
        assert_eq!(mode_text(0o754), "rwxr-xr-- (754)");
        assert_eq!(mode_text(0o1005), "------r-x (1005)");
    }

    #[test]
    fn counts_without_following_links() {
        let dir = std::env::temp_dir().join(format!("rusty-count-{}", std::process::id()));
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("a/one"), "12345").unwrap();
        fs::write(dir.join("a/b/two"), "123").unwrap();
        std::os::unix::fs::symlink("/usr", dir.join("a/usr")).unwrap();
        let t = Tally::default();
        count(vec![dir.clone()], &t);
        assert_eq!((t.files.load(Relaxed), t.folders.load(Relaxed)), (3, 2));
        assert_eq!(t.bytes.load(Relaxed), 8 + "/usr".len() as u64);
        assert!(t.done.load(Relaxed));
        fs::remove_dir_all(&dir).unwrap();
    }
}
