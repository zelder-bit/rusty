//! File model, classification, formatting and blocking file operations.
//! Everything here is plain data or runs on worker threads, so it only
//! passes URIs and strings across thread boundaries.

use gtk::{gio, glib, prelude::*};
use std::path::{Path, PathBuf};

pub const ATTRS: &str = "standard::name,standard::display-name,standard::type,standard::size,\
standard::is-hidden,standard::is-backup,standard::icon,standard::symbolic-icon,\
standard::content-type,standard::fast-content-type,standard::target-uri,time::modified,\
thumbnail::path,trash::orig-path,access::can-execute";

/// One entry of a folder listing. Plain data so it can be built off-thread.
#[derive(Clone, Debug, PartialEq)]
pub struct FileItem {
    pub uri: String,
    pub name: String,
    pub display: String,
    pub is_dir: bool,
    pub target_uri: Option<String>,
    pub size: u64,
    pub mtime: u64,
    pub hidden: bool,
    pub ctype: String,
    pub kind: Kind,
    /// The full-colour and the one-colour icon. Which one to draw is a setting,
    /// and settings can't be read on the worker thread that builds this.
    pub icon: Option<String>,
    pub symbolic_icon: Option<String>,
    pub thumb_path: Option<PathBuf>,
    pub local_path: Option<PathBuf>,
    pub orig_path: Option<PathBuf>,
    pub type_desc: String,
    /// Allowed to run as a program (for a folder: to be entered).
    pub executable: bool,
}

impl FileItem {
    pub fn from_info(file: &gio::File, info: &gio::FileInfo) -> Self {
        let name = info.name().to_string_lossy().into_owned();
        let display = info.display_name().to_string();
        let ftype = info.file_type();
        let is_dir = matches!(ftype, gio::FileType::Directory | gio::FileType::Mountable);
        let ctype = info
            .content_type()
            .or_else(|| info.attribute_string("standard::fast-content-type"))
            .map(|s| s.to_string())
            .unwrap_or_default();
        // Not `icon()`: GLib logs a critical warning when the file has none.
        let icon_text = |a: &str| {
            let icon = info.attribute_object(a).and_downcast::<gio::Icon>()?;
            IconExt::to_string(&icon).map(|s| s.to_string())
        };
        let bytes_attr = |a: &str| {
            info.attribute_byte_string(a)
                .map(|s| PathBuf::from(s.as_str()))
        };
        FileItem {
            uri: file.uri().to_string(),
            display: if display.is_empty() { name.clone() } else { display },
            hidden: info.is_hidden() || info.is_backup() || name.starts_with('.'),
            name,
            is_dir,
            target_uri: info.attribute_string("standard::target-uri").map(|s| s.to_string()),
            size: if is_dir { 0 } else { info.size().max(0) as u64 },
            mtime: info.attribute_uint64("time::modified"),
            kind: kind_for(&ctype, is_dir),
            type_desc: describe_type(&ctype, is_dir),
            ctype,
            icon: icon_text("standard::icon"),
            symbolic_icon: icon_text("standard::symbolic-icon"),
            thumb_path: bytes_attr("thumbnail::path"),
            local_path: file.path(),
            orig_path: bytes_attr("trash::orig-path"),
            executable: info.boolean("access::can-execute"),
        }
    }

    pub fn file(&self) -> gio::File {
        gio::File::for_uri(&self.uri)
    }

    /// Where to navigate / what to open (follows mountable targets).
    pub fn location(&self) -> gio::File {
        match &self.target_uri {
            Some(t) => gio::File::for_uri(t),
            None => self.file(),
        }
    }

    /// The icon to draw. GIO ends a colour icon's list of names with the
    /// one-colour ones, so a theme without the colour icon still shows one.
    pub fn gicon(&self, full_colour: bool) -> Option<gio::Icon> {
        let (first, second) = if full_colour { (&self.icon, &self.symbolic_icon) } else { (&self.symbolic_icon, &self.icon) };
        first.as_ref().or(second.as_ref()).and_then(|s| gio::Icon::for_string(s).ok())
    }
}

pub fn list_dir(uri: &str) -> (Vec<FileItem>, Option<glib::Error>, Option<u64>) {
    let folder = gio::File::for_uri(uri);
    let mut items = vec![];
    let mut err = None;
    match folder.enumerate_children(ATTRS, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
        Ok(en) => {
            loop {
                match en.next_file(gio::Cancellable::NONE) {
                    Ok(Some(info)) => items.push(FileItem::from_info(&en.child(&info), &info)),
                    Ok(None) => break,
                    Err(_) => continue,
                }
            }
            let _ = en.close(gio::Cancellable::NONE);
        }
        Err(e) => err = Some(e),
    }
    let free = folder
        .query_filesystem_info("filesystem::free", gio::Cancellable::NONE)
        .ok()
        .filter(|i| i.has_attribute("filesystem::free"))
        .map(|i| i.attribute_uint64("filesystem::free"));
    (items, err, free)
}

/// The place typed as `text`: a path, `~/…`, an address such as `smb://…`, or
/// a name inside `base`.
pub fn parse_location(text: &str, base: &gio::File) -> gio::File {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            gio::File::for_path(glib::home_dir()).resolve_relative_path(rest.trim_start_matches('/'))
        }
        _ if text.starts_with('/') || text.contains(":/") => gio::File::for_parse_name(text),
        _ => base.resolve_relative_path(text),
    }
}

/// A folder inside another, as the location entry offers it.
#[derive(Debug, PartialEq)]
pub struct Subfolder {
    pub name: String,
    /// As in `FileItem`: a dotfolder, a backup or listed in a `.hidden` file.
    pub hidden: bool,
}

/// The folders in `dir`, links to folders included, in the order Rusty lists
/// them. Empty if it can't be read.
pub fn subfolders(dir: &Path) -> Vec<Subfolder> {
    let attrs = "standard::name,standard::type,standard::is-hidden,standard::is-backup";
    let mut out: Vec<Subfolder> = gio::File::for_path(dir)
        .enumerate_children(attrs, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
        .into_iter()
        .flatten()
        .map_while(Result::ok)
        .filter(|i| i.file_type() == gio::FileType::Directory)
        .filter_map(|i| {
            let name = i.name().into_os_string().into_string().ok()?;
            Some(Subfolder { hidden: i.is_hidden() || i.is_backup() || name.starts_with('.'), name })
        })
        .collect();
    out.sort_by_cached_key(|f| natural_key(&f.name));
    out
}

const DOC: &[&str] = &["application/msword", "application/rtf", "application/vnd.oasis.opendocument.text",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document"];
const SHEET: &[&str] = &["application/vnd.ms-excel", "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "text/csv"];
const PRES: &[&str] = &["application/vnd.ms-powerpoint", "application/vnd.oasis.opendocument.presentation",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation"];
const ARCHIVE: &[&str] = &["zip", "tar", "rar", "7z", "gzip", "bzip", "xz", "zstd", "compressed", "archive",
    "x-cd-image", "debian-package", "x-rpm"];
const CODE: &[&str] = &["x-python", "javascript", "x-csrc", "x-chdr", "x-c++", "x-java", "x-rust", "x-go",
    "x-shellscript", "json", "xml", "x-ruby", "x-php", "html", "css", "x-perl", "yaml", "x-sql",
    "x-makefile", "x-cmake", "typescript", "x-lua", "toml"];
const EXEC: &[&str] = &["application/x-executable", "application/x-sharedlib", "application/x-pie-executable",
    "application/x-desktop", "application/vnd.appimage", "application/x-iso9660-appimage"];

/// What a file is, for colouring tiles. `css_class()` matches data/style.css.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Spreadsheet,
    Presentation,
    Pdf,
    Archive,
    Code,
    Text,
    Executable,
    Other,
}

impl Kind {
    pub fn css_class(self) -> &'static str {
        match self {
            Kind::Folder => "kind-folder",
            Kind::Image => "kind-image",
            Kind::Video => "kind-video",
            Kind::Audio => "kind-audio",
            Kind::Document => "kind-document",
            Kind::Spreadsheet => "kind-spreadsheet",
            Kind::Presentation => "kind-presentation",
            Kind::Pdf => "kind-pdf",
            Kind::Archive => "kind-archive",
            Kind::Code => "kind-code",
            Kind::Text => "kind-text",
            Kind::Executable => "kind-executable",
            Kind::Other => "kind-other",
        }
    }
}

pub fn kind_for(ctype: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let mime = gio::content_type_get_mime_type(ctype)
        .map(|s| s.to_string())
        .unwrap_or_else(|| ctype.to_string());
    let m = mime.as_str();
    if m.starts_with("image/") { Kind::Image }
    else if m.starts_with("video/") { Kind::Video }
    else if m.starts_with("audio/") { Kind::Audio }
    else if m == "application/pdf" { Kind::Pdf }
    else if DOC.contains(&m) { Kind::Document }
    else if SHEET.contains(&m) { Kind::Spreadsheet }
    else if PRES.contains(&m) { Kind::Presentation }
    else if ARCHIVE.iter().any(|h| m.contains(h)) { Kind::Archive }
    else if CODE.iter().any(|h| m.contains(h)) { Kind::Code }
    else if m.starts_with("text/") { Kind::Text }
    else if EXEC.contains(&m) { Kind::Executable }
    else { Kind::Other }
}

/// A local file's content type, guessed from its name and start;
/// `inode/directory` for a folder.
pub fn content_type_of(path: &Path, is_dir: bool) -> String {
    if is_dir { "inode/directory".to_string() } else { gio::content_type_guess(Some(path), None).0.to_string() }
}

/// Modification time in Unix seconds, or 0 if it can't be read.
pub fn mtime_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

pub fn describe_type(ctype: &str, is_dir: bool) -> String {
    if is_dir {
        return "Folder".into();
    }
    let ct = if ctype.is_empty() { "application/octet-stream" } else { ctype };
    gio::content_type_get_description(ct).to_string()
}

pub fn human_size(n: u64) -> String {
    if n < 1000 {
        return if n == 1 { "1 byte".into() } else { format!("{n} bytes") };
    }
    let mut v = n as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        v /= 1000.0;
        if v < 1000.0 || unit == "TB" {
            return format!("{v:.1} {unit}");
        }
    }
    String::new()
}

pub fn human_time(ts: u64) -> String {
    if ts == 0 {
        return String::new();
    }
    let Ok(dt) = glib::DateTime::from_unix_local(ts as i64) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let day = |d: &glib::DateTime| (d.year(), d.day_of_year());
    let fmt = |f: &str| dt.format(f).map(|s| s.to_string()).unwrap_or_default();
    if day(&dt) == day(&now) {
        return format!("Today {}", fmt("%H:%M"));
    }
    if let Ok(y) = now.add_days(-1) {
        if day(&dt) == day(&y) {
            return format!("Yesterday {}", fmt("%H:%M"));
        }
    }
    let age = now.to_unix() - dt.to_unix();
    if (0..6 * 86400).contains(&age) {
        return fmt("%A %H:%M");
    }
    if dt.year() == now.year() {
        return fmt("%d %b %H:%M");
    }
    fmt("%d %b %Y")
}

/// Split "photo.jpg" into ("photo", ".jpg"), keeping ".tar.gz"-style double
/// extensions together. Dotfiles and names without a dot have no extension.
pub fn split_ext(name: &str) -> (&str, &str) {
    let Some(i) = name.rfind('.').filter(|&i| i > 0) else {
        return (name, "");
    };
    let stem = &name[..i];
    match stem.strip_suffix(".tar") {
        Some(s) if !s.is_empty() => (s, &name[s.len()..]),
        _ => (stem, &name[i..]),
    }
}

/// A file's base name for display, or its URI if it has none.
pub fn base(f: &gio::File) -> String {
    f.basename()
        .map(|b| b.to_string_lossy().into_owned())
        .unwrap_or_else(|| f.uri().to_string())
}

/// A child of `folder` named like `name` that doesn't exist yet.
pub fn unique_child(folder: &gio::File, name: &str, copy_suffix: bool) -> gio::File {
    unique_from_parts(folder, name, split_ext(name), copy_suffix)
}

/// Like `unique_child` for a new folder: "v1.2 (2)", not "v1 (2).2".
pub fn unique_folder_child(folder: &gio::File, name: &str) -> gio::File {
    unique_from_parts(folder, name, (name, ""), false)
}

fn unique_from_parts(folder: &gio::File, name: &str, (stem, ext): (&str, &str), copy_suffix: bool) -> gio::File {
    let cand = folder.child(name);
    if !cand.query_exists(gio::Cancellable::NONE) {
        return cand;
    }
    let mut i = 1;
    loop {
        let label = match (copy_suffix, i) {
            (true, 1) => " (copy)".to_string(),
            (true, n) => format!(" (copy {n})"),
            (false, n) => format!(" ({})", n + 1),
        };
        let c = folder.child(format!("{stem}{label}{ext}"));
        if !c.query_exists(gio::Cancellable::NONE) {
            return c;
        }
        i += 1;
    }
}

fn is_dir(f: &gio::File) -> bool {
    f.query_file_type(gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE)
        == gio::FileType::Directory
}

fn children(f: &gio::File) -> Result<Vec<gio::File>, glib::Error> {
    let en = f.enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE)?;
    let mut out = vec![];
    while let Some(info) = en.next_file(gio::Cancellable::NONE)? {
        out.push(en.child(&info));
    }
    let _ = en.close(gio::Cancellable::NONE);
    Ok(out)
}

pub fn copy_tree(src: &gio::File, dst: &gio::File) -> Result<(), glib::Error> {
    if is_dir(src) {
        dst.make_directory(gio::Cancellable::NONE)?;
        for c in children(src)? {
            let name = c.basename().unwrap_or_default();
            copy_tree(&c, &dst.child(name))?;
        }
        Ok(())
    } else {
        src.copy(
            dst,
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
            gio::Cancellable::NONE,
            None,
        )
    }
}

pub fn delete_tree(f: &gio::File) -> Result<(), glib::Error> {
    if is_dir(f) {
        for c in children(f)? {
            delete_tree(&c)?;
        }
    }
    f.delete(gio::Cancellable::NONE)
}

fn move_tree(src: &gio::File, dst: &gio::File) -> Result<(), glib::Error> {
    match src.move_(
        dst,
        gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
        gio::Cancellable::NONE,
        None,
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.matches(gio::IOErrorEnum::WouldRecurse) || e.matches(gio::IOErrorEnum::NotSupported) => {
            // Folder across filesystems: copy, then remove the original.
            copy_tree(src, dst)?;
            delete_tree(src)
        }
        Err(e) => Err(e),
    }
}


/// Copy or move `sources` (URIs) into `dest` (URI). Returns error messages.
/// Whether `a` and `b` are on the same filesystem, so putting one into the
/// other is a move (like Thunar) rather than a copy.
pub fn same_filesystem(a: &gio::File, b: &gio::File) -> bool {
    let id = |f: &gio::File| {
        f.query_info("id::filesystem", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            .ok()
            .and_then(|i| i.attribute_string("id::filesystem"))
    };
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

pub fn paste(sources: Vec<String>, dest: String, mv: bool) -> Vec<String> {
    let dest = gio::File::for_uri(&dest);
    let mut errors = vec![];
    for uri in sources {
        let src = gio::File::for_uri(&uri);
        let name = base(&src);
        let same_dir = src.parent().is_some_and(|p| p.equal(&dest));
        if mv && same_dir {
            continue;
        }
        if src.equal(&dest) || dest.has_prefix(&src) {
            errors.push(format!("Can't put “{name}” inside itself"));
            continue;
        }
        let dst = unique_child(&dest, &name, same_dir);
        let r = if mv { move_tree(&src, &dst) } else { copy_tree(&src, &dst) };
        if let Err(e) = r {
            errors.push(format!("{name}: {}", e.message()));
        }
    }
    errors
}

/// Make a link to each of `paths` next to it: "Link to notes.txt".
pub fn link(paths: Vec<PathBuf>) -> Vec<String> {
    let mut errors = vec![];
    for path in paths {
        let src = gio::File::for_path(&path);
        let Some(folder) = src.parent() else { continue };
        let link = unique_child(&folder, &format!("Link to {}", base(&src)), false);
        if let Err(e) = link.make_symbolic_link(&path, gio::Cancellable::NONE) {
            errors.push(format!("{}: {}", base(&src), e.message()));
        }
    }
    errors
}

pub fn trash(uris: Vec<String>) -> Vec<String> {
    uris.iter()
        .filter_map(|u| {
            let f = gio::File::for_uri(u);
            f.trash(gio::Cancellable::NONE).err().map(|e| format!("{}: {}", base(&f), e.message()))
        })
        .collect()
}

pub fn delete(uris: Vec<String>) -> Vec<String> {
    uris.iter()
        .filter_map(|u| {
            let f = gio::File::for_uri(u);
            // Items in trash:// can be deleted directly; elsewhere recurse.
            let r = f.delete(gio::Cancellable::NONE).or_else(|_| delete_tree(&f));
            r.err().map(|e| format!("{}: {}", base(&f), e.message()))
        })
        .collect()
}

pub fn restore(pairs: Vec<(String, PathBuf)>) -> Vec<String> {
    let mut errors = vec![];
    for (uri, orig) in pairs {
        let f = gio::File::for_uri(&uri);
        let mut target = gio::File::for_path(&orig);
        let r = (|| {
            if let Some(parent) = target.parent() {
                if !parent.query_exists(gio::Cancellable::NONE) {
                    parent.make_directory_with_parents(gio::Cancellable::NONE)?;
                }
                if target.query_exists(gio::Cancellable::NONE) {
                    target = unique_child(&parent, &base(&target), false);
                }
            }
            f.move_(&target, gio::FileCopyFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE, None)
        })();
        if let Err(e) = r {
            errors.push(format!("{}: {}", base(&f), e.message()));
        }
    }
    errors
}

pub fn empty_trash() -> Vec<String> {
    let trash = gio::File::for_uri("trash:///");
    match children(&trash) {
        Ok(items) => delete(items.iter().map(|f| f.uri().to_string()).collect()),
        Err(e) => vec![e.message().to_string()],
    }
}

/// Natural sort key: "file2" < "file10".
pub fn natural_key(s: &str) -> Vec<(u8, u128, String)> {
    let mut out = vec![];
    let mut num = String::new();
    let mut txt = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_digit() {
            if !txt.is_empty() {
                out.push((1, 0, std::mem::take(&mut txt)));
            }
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((0, num.parse().unwrap_or(u128::MAX), String::new()));
                num.clear();
            }
            txt.push(c);
        }
    }
    if !num.is_empty() {
        out.push((0, num.parse().unwrap_or(u128::MAX), String::new()));
    }
    if !txt.is_empty() {
        out.push((1, 0, txt));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_follow_the_setting() {
        let info = gio::FileInfo::new();
        info.set_name("a.txt");
        info.set_display_name("a.txt");
        info.set_content_type("text/plain");
        info.set_file_type(gio::FileType::Regular);
        info.set_is_hidden(false);
        info.set_attribute_boolean("standard::is-backup", false);
        info.set_size(1);
        let names = |full_colour| -> Vec<String> {
            let item = FileItem::from_info(&gio::File::for_path("/tmp/a.txt"), &info);
            let Some(icon) = item.gicon(full_colour) else { return vec![] };
            icon.downcast::<gio::ThemedIcon>().unwrap().names().iter().map(|n| n.to_string()).collect()
        };
        assert!(names(false).is_empty() && names(true).is_empty());
        // Only one of the two: use it either way.
        info.set_icon(&gio::ThemedIcon::new("text-plain"));
        assert_eq!(names(false)[0], "text-plain");
        info.set_symbolic_icon(&gio::ThemedIcon::new("text-x-generic-symbolic"));
        assert_eq!(names(false)[0], "text-x-generic-symbolic");
        // In colour, the one-colour name comes last, for themes without the other.
        assert_eq!(names(true), ["text-plain", "text-plain-symbolic"]);
    }

    #[test]
    fn split_ext_cases() {
        assert_eq!(split_ext("photo.jpg"), ("photo", ".jpg"));
        assert_eq!(split_ext("backup.tar.gz"), ("backup", ".tar.gz"));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("README"), ("README", ""));
        assert_eq!(split_ext(".tar.gz"), (".tar", ".gz"));
    }

    #[test]
    fn links_never_replace_anything() {
        let dir = std::env::temp_dir().join(format!("rusty-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        assert!(link(vec![dir.join("a.txt")]).is_empty() && link(vec![dir.join("a.txt")]).is_empty());
        assert_eq!(std::fs::read_link(dir.join("Link to a (2).txt")).unwrap(), dir.join("a.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn typed_locations() {
        let base = gio::File::for_path("/srv/data");
        let path = |text: &str| parse_location(text, &base).path().unwrap();
        let home = glib::home_dir();
        assert_eq!(path("/etc"), Path::new("/etc"));
        assert_eq!(path("~"), home);
        assert_eq!(path("~/Music"), home.join("Music"));
        assert_eq!(path("photos/2024"), Path::new("/srv/data/photos/2024"));
        assert_eq!(path("../logs"), Path::new("/srv/logs"));
        assert_eq!(path("a b.txt"), Path::new("/srv/data/a b.txt"));
        assert_eq!(path("~backup"), Path::new("/srv/data/~backup"));
        assert_eq!(path(""), Path::new("/srv/data"));
        assert_eq!(path("file:///etc/fonts"), Path::new("/etc/fonts"));
        assert_eq!(path("file:/etc"), Path::new("/etc"));
    }

    #[test]
    fn subfolders_only() {
        let dir = std::env::temp_dir().join(format!("rusty-subfolders-{}", std::process::id()));
        for d in ["b10", "b2", ".dot", "secret"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("file"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "secret\n").unwrap();
        std::os::unix::fs::symlink(dir.join("b2"), dir.join("link")).unwrap();
        std::os::unix::fs::symlink(dir.join("file"), dir.join("file link")).unwrap();
        let found: Vec<_> = subfolders(&dir).into_iter().map(|f| (f.name, f.hidden)).collect();
        let want = [(".dot", true), ("b2", false), ("b10", false), ("link", false), ("secret", true)];
        assert_eq!(found, want.map(|(n, h)| (n.to_string(), h)));
        assert!(subfolders(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "file2", "File1"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, ["File1", "file2", "file10"]);
    }
}
