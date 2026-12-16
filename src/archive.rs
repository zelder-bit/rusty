//! Compress to .zip / .tar.gz and extract .zip, .7z, tarballs (.tar, .gz, .xz,
//! .bz2, .zst) and single compressed files, in pure Rust
//! so nothing extra needs to be installed. Runs on worker threads.

use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Zip,
    TarGz,
}

impl Format {
    pub const ALL: [Format; 2] = [Format::Zip, Format::TarGz];

    /// Stable id used as the menu action target.
    pub fn id(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::TarGz => "tar.gz",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "Zip archive (.zip)",
            Format::TarGz => "Tarball (.tar.gz)",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::TarGz => ".tar.gz",
        }
    }
}

/// Archive name for a selection: "Photos.zip" for one item, "Archive.zip" for several.
pub fn suggested_name(paths: &[PathBuf], fmt: Format) -> String {
    let stem = match paths {
        [one] => {
            let name = one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if one.is_dir() {
                name
            } else {
                crate::fileops::split_ext(&name).0.to_string()
            }
        }
        _ => "Archive".to_string(),
    };
    format!("{stem}{}", fmt.ext())
}

/// Archive types Rusty can extract, recognised by file name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ArchiveKind {
    Zip,
    SevenZip,
    Tar(Codec),
    /// A single compressed file, such as `notes.txt.gz`.
    Single(Codec),
}

/// The compression wrapped around a tarball or a single file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Codec {
    None,
    Gzip,
    Xz,
    Bzip2,
    Zstd,
}

/// Longest extensions first, so ".tar.gz" wins over ".gz".
const EXTRACTABLE: &[(&str, ArchiveKind)] = &[
    (".tar.gz", ArchiveKind::Tar(Codec::Gzip)),
    (".tar.xz", ArchiveKind::Tar(Codec::Xz)),
    (".tar.bz2", ArchiveKind::Tar(Codec::Bzip2)),
    (".tar.zst", ArchiveKind::Tar(Codec::Zstd)),
    (".tgz", ArchiveKind::Tar(Codec::Gzip)),
    (".txz", ArchiveKind::Tar(Codec::Xz)),
    (".tbz2", ArchiveKind::Tar(Codec::Bzip2)),
    (".tbz", ArchiveKind::Tar(Codec::Bzip2)),
    (".tzst", ArchiveKind::Tar(Codec::Zstd)),
    (".tar", ArchiveKind::Tar(Codec::None)),
    (".zip", ArchiveKind::Zip),
    (".7z", ArchiveKind::SevenZip),
    (".gz", ArchiveKind::Single(Codec::Gzip)),
    (".xz", ArchiveKind::Single(Codec::Xz)),
    (".bz2", ArchiveKind::Single(Codec::Bzip2)),
    (".zst", ArchiveKind::Single(Codec::Zstd)),
];

/// The archive kind and the name without its extension, if extractable.
fn classify(name: &str) -> Option<(ArchiveKind, &str)> {
    let lower = name.to_lowercase();
    EXTRACTABLE
        .iter()
        .find(|(ext, _)| lower.ends_with(ext) && lower.len() > ext.len())
        .map(|&(ext, kind)| (kind, &name[..name.len() - ext.len()]))
}

/// The name without its archive extension, if it's a format we can extract.
pub fn strip_archive_ext(name: &str) -> Option<&str> {
    classify(name).map(|(_, stem)| stem)
}

pub fn can_extract(name: &str) -> bool {
    classify(name).is_some()
}

/// True when `name` decompresses to one file rather than a folder.
pub fn extracts_to_file(name: &str) -> bool {
    matches!(classify(name), Some((ArchiveKind::Single(_), _)))
}

/// Create `dest` containing `sources`. On failure the partial archive is removed.
pub fn compress(sources: &[PathBuf], dest: &Path, fmt: Format) -> io::Result<()> {
    let r = match fmt {
        Format::Zip => compress_zip(sources, dest),
        Format::TarGz => compress_tar_gz(sources, dest),
    };
    if r.is_err() {
        let _ = fs::remove_file(dest);
    }
    r
}

fn file_name(p: &Path) -> io::Result<&std::ffi::OsStr> {
    p.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad file name"))
}

fn compress_tar_gz(sources: &[PathBuf], dest: &Path) -> io::Result<()> {
    let file = File::create(dest)?;
    let mut tar = tar::Builder::new(GzEncoder::new(BufWriter::new(file), Compression::default()));
    tar.follow_symlinks(false);
    for src in sources {
        let name = file_name(src)?;
        if fs::symlink_metadata(src)?.is_dir() {
            tar.append_dir_all(name, src)?;
        } else {
            tar.append_path_with_name(src, name)?;
        }
    }
    tar.into_inner()?.finish()?;
    Ok(())
}

fn compress_zip(sources: &[PathBuf], dest: &Path) -> io::Result<()> {
    let file = File::create(dest)?;
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    for src in sources {
        let name = file_name(src)?.to_string_lossy().into_owned();
        add_zip_entry(&mut zip, src, &name, dest)?;
    }
    zip.finish()?;
    Ok(())
}

fn add_zip_entry<W: io::Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    name: &str,
    archive: &Path,
) -> io::Result<()> {
    if path == archive {
        return Ok(()); // never put the archive inside itself
    }
    let meta = fs::symlink_metadata(path)?;
    let opts = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(meta.permissions().mode() & 0o7777)
        .large_file(meta.len() >= 0xFFFF_FFFF);
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path)?;
        zip.add_symlink(name, target.to_string_lossy(), opts)?;
    } else if meta.is_dir() {
        zip.add_directory(format!("{name}/"), opts)?;
        let mut children: Vec<_> = fs::read_dir(path)?.filter_map(Result::ok).collect();
        children.sort_by_key(|e| e.file_name());
        for c in children {
            let child = format!("{name}/{}", c.file_name().to_string_lossy());
            add_zip_entry(zip, &c.path(), &child, archive)?;
        }
    } else if meta.is_file() {
        zip.start_file(name, opts)?;
        io::copy(&mut File::open(path)?, zip)?;
    }
    Ok(())
}

/// Wrap `file` in the decoder for `codec`.
fn decoder<'a>(codec: Codec, file: BufReader<File>) -> io::Result<Box<dyn Read + 'a>> {
    Ok(match codec {
        Codec::None => Box::new(file),
        Codec::Gzip => Box::new(MultiGzDecoder::new(file)),
        Codec::Xz => Box::new(lzma_rust2::XzReader::new(file, true)),
        Codec::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(file)),
        Codec::Zstd => Box::new(
            ruzstd::decoding::StreamingDecoder::new(file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        ),
    })
}

/// Extract `archive` to `dest`, which is created here and must not exist yet.
/// For a folder archive `dest` is the new folder; for a single compressed
/// file (`notes.txt.gz`) it's the decompressed file. Entries that would
/// escape `dest` (absolute paths, "..") are refused. On failure `dest` is removed.
pub fn extract(archive: &Path, dest: &Path) -> io::Result<()> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some((kind, _)) = classify(&name) else {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "Unsupported archive type"));
    };
    if let ArchiveKind::Single(codec) = kind {
        let r = (|| {
            let mut out = BufWriter::new(File::create_new(dest)?);
            io::copy(&mut decoder(codec, BufReader::new(File::open(archive)?))?, &mut out)?;
            out.into_inner().map_err(|e| e.into_error())?.sync_all()
        })();
        if r.is_err() {
            let _ = fs::remove_file(dest);
        }
        return r;
    }
    fs::create_dir(dest)?;
    let r = (|| {
        let file = BufReader::new(File::open(archive)?);
        match kind {
            ArchiveKind::Zip => Ok(zip::ZipArchive::new(file)?.extract(dest)?),
            ArchiveKind::SevenZip => extract_7z(file, dest),
            ArchiveKind::Tar(codec) => tar::Archive::new(decoder(codec, file)?).unpack(dest),
            ArchiveKind::Single(_) => unreachable!(),
        }
    })();
    if r.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    r
}

/// The path of an archive entry inside `dest`, or None if it would escape it.
fn safe_join(dest: &Path, entry: &str) -> Option<PathBuf> {
    let mut out = dest.to_path_buf();
    for part in Path::new(&entry.replace('\\', "/")).components() {
        match part {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out != dest).then_some(out)
}

fn extract_7z(file: BufReader<File>, dest: &Path) -> io::Result<()> {
    let to_io = |e: sevenz_rust2::Error| match e {
        sevenz_rust2::Error::Io(e, _) => e,
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) => {
            io::Error::new(io::ErrorKind::Unsupported, "Password-protected 7z archives aren't supported")
        }
        e => io::Error::new(io::ErrorKind::InvalidData, e.to_string()),
    };
    sevenz_rust2::decompress_with_extract_fn(file, dest, |entry, reader, _| {
        let path = safe_join(dest, entry.name()).ok_or_else(|| {
            sevenz_rust2::Error::Other(format!("Refused unsafe path “{}”", entry.name()).into())
        })?;
        if entry.is_directory() {
            fs::create_dir_all(&path)?;
        } else {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            io::copy(reader, &mut BufWriter::new(File::create(&path)?))?;
        }
        Ok(true)
    })
    .map_err(to_io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rusty-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample(root: &Path) -> Vec<PathBuf> {
        fs::create_dir_all(root.join("folder/sub")).unwrap();
        fs::write(root.join("folder/a.txt"), "alpha").unwrap();
        fs::write(root.join("folder/sub/b.txt"), "beta").unwrap();
        fs::write(root.join("top.txt"), "top").unwrap();
        vec![root.join("folder"), root.join("top.txt")]
    }

    fn roundtrip(fmt: Format) {
        let root = tmp(fmt.ext().trim_start_matches('.'));
        let srcs = sample(&root);
        let arch = root.join(suggested_name(&srcs, fmt));
        compress(&srcs, &arch, fmt).unwrap();
        let out = root.join("out");
        extract(&arch, &out).unwrap();
        assert_eq!(fs::read_to_string(out.join("folder/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(out.join("folder/sub/b.txt")).unwrap(), "beta");
        assert_eq!(fs::read_to_string(out.join("top.txt")).unwrap(), "top");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn zip_roundtrip() {
        roundtrip(Format::Zip);
    }

    #[test]
    fn tar_gz_roundtrip() {
        roundtrip(Format::TarGz);
    }

    fn check_sample(out: &Path) {
        assert_eq!(fs::read_to_string(out.join("folder/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(out.join("folder/sub/b.txt")).unwrap(), "beta");
        assert_eq!(fs::read_to_string(out.join("top.txt")).unwrap(), "top");
    }

    /// Fixtures made with the xz, bzip2, zstd, gzip and 7z command-line tools.
    #[test]
    fn extracts_other_formats() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        let root = tmp("formats");
        for name in ["sample.tar.xz", "sample.tar.bz2", "sample.tar.zst", "sample.7z"] {
            let out = root.join(name.replace('.', "_"));
            extract(&data.join(name), &out).unwrap_or_else(|e| panic!("{name}: {e}"));
            check_sample(&out);
        }
        for (name, text) in [
            ("note.txt.gz", "hello gzip"),
            ("note.txt.xz", "hello xz"),
            ("note.txt.bz2", "hello bz2"),
            ("note.txt.zst", "hello zstd"),
        ] {
            assert!(extracts_to_file(name));
            assert_eq!(strip_archive_ext(name), Some("note.txt"));
            let out = root.join(name.replace('.', "_"));
            extract(&data.join(name), &out).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(fs::read_to_string(&out).unwrap(), text);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn failed_extract_cleans_up() {
        let root = tmp("bad");
        let bad = root.join("broken.tar.xz");
        fs::write(&bad, "not an archive").unwrap();
        assert!(extract(&bad, &root.join("out")).is_err());
        assert!(!root.join("out").exists());
        let bad = root.join("broken.txt.zst");
        fs::write(&bad, "not zstd").unwrap();
        assert!(extract(&bad, &root.join("broken.txt")).is_err());
        assert!(!root.join("broken.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn safe_join_refuses_escapes() {
        let d = Path::new("/x/out");
        assert_eq!(safe_join(d, "a/b.txt"), Some(PathBuf::from("/x/out/a/b.txt")));
        assert_eq!(safe_join(d, "./a"), Some(PathBuf::from("/x/out/a")));
        assert_eq!(safe_join(d, "a\\b"), Some(PathBuf::from("/x/out/a/b")));
        assert_eq!(safe_join(d, "../evil"), None);
        assert_eq!(safe_join(d, "a/../../evil"), None);
        assert_eq!(safe_join(d, "/etc/passwd"), None);
        assert_eq!(safe_join(d, ""), None);
    }

    #[test]
    fn names() {
        assert_eq!(suggested_name(&[PathBuf::from("/x/report.pdf")], Format::Zip), "report.zip");
        assert_eq!(suggested_name(&[PathBuf::from("/x/a"), PathBuf::from("/x/b")], Format::TarGz), "Archive.tar.gz");
        assert_eq!(strip_archive_ext("Photos.tar.gz"), Some("Photos"));
        assert_eq!(strip_archive_ext("x.ZIP"), Some("x"));
        assert!(!can_extract("notes.txt"));
        assert!(!can_extract(".zip"));
        assert_eq!(strip_archive_ext("linux-6.1.tar.xz"), Some("linux-6.1"));
        assert_eq!(strip_archive_ext("pkg.tar.zst"), Some("pkg"));
        assert_eq!(strip_archive_ext("files.7z"), Some("files"));
        assert!(!extracts_to_file("pkg.tar.gz"));
    }
}
