//! Compress to .zip / .tar.gz and extract .zip / .tar / .tar.gz, in pure Rust
//! so nothing extra needs to be installed. Runs on worker threads.

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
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
    Tar,
    TarGz,
}

const EXTRACTABLE: &[(&str, ArchiveKind)] = &[
    (".tar.gz", ArchiveKind::TarGz),
    (".tgz", ArchiveKind::TarGz),
    (".tar", ArchiveKind::Tar),
    (".zip", ArchiveKind::Zip),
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

/// Extract `archive` into the new folder `dest` (created here).
/// Entries that would escape `dest` (absolute paths, "..") are refused by
/// both the zip and tar readers.
pub fn extract(archive: &Path, dest: &Path) -> io::Result<()> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some((kind, _)) = classify(&name) else {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "Unsupported archive type"));
    };
    fs::create_dir(dest)?;
    let r = (|| {
        let file = BufReader::new(File::open(archive)?);
        match kind {
            ArchiveKind::Zip => Ok(zip::ZipArchive::new(file)?.extract(dest)?),
            ArchiveKind::TarGz => tar::Archive::new(GzDecoder::new(file)).unpack(dest),
            ArchiveKind::Tar => tar::Archive::new(file).unpack(dest),
        }
    })();
    if r.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    r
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

    #[test]
    fn names() {
        assert_eq!(suggested_name(&[PathBuf::from("/x/report.pdf")], Format::Zip), "report.zip");
        assert_eq!(suggested_name(&[PathBuf::from("/x/a"), PathBuf::from("/x/b")], Format::TarGz), "Archive.tar.gz");
        assert_eq!(strip_archive_ext("Photos.tar.gz"), Some("Photos"));
        assert_eq!(strip_archive_ext("x.ZIP"), Some("x"));
        assert!(!can_extract("notes.txt"));
        assert!(!can_extract(".zip"));
    }
}
