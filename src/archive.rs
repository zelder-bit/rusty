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
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "zip" => Some(Format::Zip),
            "tar.gz" => Some(Format::TarGz),
            _ => None,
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
                strip_archive_ext(&name)
                    .map(str::to_string)
                    .unwrap_or_else(|| match name.rfind('.') {
                        Some(i) if i > 0 => name[..i].to_string(),
                        _ => name.clone(),
                    })
            }
        }
        _ => "Archive".to_string(),
    };
    format!("{stem}{}", fmt.ext())
}

const EXTRACTABLE: &[&str] = &[".tar.gz", ".tgz", ".tar", ".zip"];

/// The name without its archive extension, if it's a format we can extract.
pub fn strip_archive_ext(name: &str) -> Option<&str> {
    let lower = name.to_lowercase();
    EXTRACTABLE
        .iter()
        .find(|e| lower.ends_with(*e) && lower.len() > e.len())
        .map(|e| &name[..name.len() - e.len()])
}

pub fn can_extract(name: &str) -> bool {
    strip_archive_ext(name).is_some()
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Create `dest` containing `sources`. On failure the partial archive is removed.
pub fn compress(sources: &[PathBuf], dest: &Path, fmt: Format) -> Result<(), String> {
    let r = match fmt {
        Format::Zip => compress_zip(sources, dest),
        Format::TarGz => compress_tar_gz(sources, dest),
    };
    if r.is_err() {
        let _ = fs::remove_file(dest);
    }
    r
}

fn compress_tar_gz(sources: &[PathBuf], dest: &Path) -> Result<(), String> {
    let file = File::create(dest).map_err(err)?;
    let mut tar = tar::Builder::new(GzEncoder::new(BufWriter::new(file), Compression::default()));
    tar.follow_symlinks(false);
    for src in sources {
        let name = src.file_name().ok_or("bad file name")?;
        let meta = fs::symlink_metadata(src).map_err(err)?;
        if meta.is_dir() {
            tar.append_dir_all(name, src).map_err(err)?;
        } else {
            tar.append_path_with_name(src, name).map_err(err)?;
        }
    }
    tar.into_inner().map_err(err)?.finish().map_err(err)?;
    Ok(())
}

fn compress_zip(sources: &[PathBuf], dest: &Path) -> Result<(), String> {
    let file = File::create(dest).map_err(err)?;
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    for src in sources {
        let name = src.file_name().ok_or("bad file name")?.to_string_lossy().into_owned();
        add_zip_entry(&mut zip, src, &name, dest)?;
    }
    zip.finish().map_err(err)?;
    Ok(())
}

fn add_zip_entry<W: io::Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    name: &str,
    archive: &Path,
) -> Result<(), String> {
    if path == archive {
        return Ok(()); // never put the archive inside itself
    }
    let meta = fs::symlink_metadata(path).map_err(err)?;
    let opts = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(meta.permissions().mode() & 0o7777)
        .large_file(meta.len() >= 0xFFFF_FFFF);
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path).map_err(err)?;
        zip.add_symlink(name, target.to_string_lossy(), opts).map_err(err)?;
    } else if meta.is_dir() {
        zip.add_directory(format!("{name}/"), opts).map_err(err)?;
        let mut children: Vec<_> = fs::read_dir(path).map_err(err)?.filter_map(Result::ok).collect();
        children.sort_by_key(|e| e.file_name());
        for c in children {
            let child = format!("{name}/{}", c.file_name().to_string_lossy());
            add_zip_entry(zip, &c.path(), &child, archive)?;
        }
    } else if meta.is_file() {
        zip.start_file(name, opts).map_err(err)?;
        let mut f = File::open(path).map_err(err)?;
        io::copy(&mut f, zip).map_err(err)?;
    }
    Ok(())
}

/// Extract `archive` into the new folder `dest` (created here).
/// Entries that would escape `dest` (absolute paths, "..") are refused by
/// both the zip and tar readers.
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir(dest).map_err(err)?;
    let name = archive.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let r = (|| {
        let file = File::open(archive).map_err(err)?;
        if name.ends_with(".zip") {
            let mut z = zip::ZipArchive::new(BufReader::new(file)).map_err(err)?;
            z.extract(dest).map_err(err)
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            tar::Archive::new(GzDecoder::new(BufReader::new(file))).unpack(dest).map_err(err)
        } else if name.ends_with(".tar") {
            tar::Archive::new(BufReader::new(file)).unpack(dest).map_err(err)
        } else {
            Err("Unsupported archive type".into())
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
