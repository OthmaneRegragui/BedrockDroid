use crate::ProvisionError;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// `std::io::copy` writes in 8 KiB chunks, which means ~250,000 write syscalls
/// for a 2 GB system image. Buffering the output cuts that by ~32x.
const COPY_BUFFER_SIZE: usize = 256 * 1024;

/// Extract a ZIP archive, stripping a single shared top-level directory.
///
/// Absolute paths, parent traversal, and symlink entries are rejected.
pub fn extract_zip(archive_path: &Path, destination: &Path) -> Result<(), ProvisionError> {
    let file = std::fs::File::open(archive_path)
        .map_err(|source| ProvisionError::io(archive_path, source))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| ProvisionError::Archive {
        path: archive_path.to_path_buf(),
        details: error.to_string(),
    })?;

    let mut names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: error.to_string(),
            })?;
        names.push(entry.name().to_owned());
    }
    let prefix = single_root_prefix(&names);

    std::fs::create_dir_all(destination)
        .map_err(|source| ProvisionError::io(destination, source))?;

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: error.to_string(),
            })?;
        let Some(enclosed) = entry.enclosed_name() else {
            return Err(ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: format!("unsafe archive entry `{}`", entry.name()),
            });
        };
        let relative = match &prefix {
            Some(prefix) => match enclosed.strip_prefix(prefix) {
                Ok(path) => path.to_path_buf(),
                Err(_) => enclosed.clone(),
            },
            None => enclosed.clone(),
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = safe_destination(destination, &relative)?;

        if let Some(mode) = entry.unix_mode()
            && mode & 0o170_000 == 0o120_000
        {
            return Err(ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: format!("refusing symlink entry `{}`", entry.name()),
            });
        }

        if entry.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|source| ProvisionError::io(&target, source))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
        }
        let output =
            std::fs::File::create(&target).map_err(|source| ProvisionError::io(&target, source))?;
        let mut output = std::io::BufWriter::with_capacity(COPY_BUFFER_SIZE, output);
        std::io::copy(&mut entry, &mut output)
            .map_err(|source| ProvisionError::io(&target, source))?;
        output
            .flush()
            .map_err(|source| ProvisionError::io(&target, source))?;

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let mode = mode & 0o777;
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

fn single_root_prefix(names: &[String]) -> Option<PathBuf> {
    let mut first_component: Option<String> = None;
    let mut top_level_dirs: Vec<String> = Vec::new();
    let mut saw_nested_entry = false;
    for name in names {
        let normalized = name.replace('\\', "/");
        if normalized.starts_with("__MACOSX/") {
            continue;
        }
        let components: Vec<&str> = normalized
            .split('/')
            .filter(|component| !component.is_empty())
            .collect();
        let Some(component) = components.first() else {
            continue;
        };
        if components.len() == 1 {
            // An explicit directory entry such as `x86_64/` belongs to the
            // archive's top level. It must match the eventual shared root; a
            // second top-level directory means there is no common root.
            if normalized.ends_with('/') {
                top_level_dirs.push((*component).to_owned());
                continue;
            }
            // A file at the archive top level also defeats root stripping.
            return None;
        }
        saw_nested_entry = true;
        match &first_component {
            None => first_component = Some((*component).to_owned()),
            Some(existing) if existing != component => return None,
            Some(_) => {}
        }
    }

    let root = first_component?;
    if top_level_dirs.iter().any(|dir| dir != &root) {
        return None;
    }
    saw_nested_entry.then(|| PathBuf::from(root))
}

fn safe_destination(root: &Path, relative: &Path) -> Result<PathBuf, ProvisionError> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ProvisionError::Archive {
            path: root.to_path_buf(),
            details: format!("unsafe relative path `{}`", relative.display()),
        });
    }
    Ok(root.join(relative))
}

/// Extract a gzipped tar archive, stripping a single shared top-level
/// directory.
///
/// Absolute paths, parent traversal, symlinks, hard links, and special device
/// entries are rejected.
pub fn extract_tar_gz(archive_path: &Path, destination: &Path) -> Result<(), ProvisionError> {
    let file = std::fs::File::open(archive_path)
        .map_err(|source| ProvisionError::io(archive_path, source))?;
    let decoder = flate2::read::MultiGzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    std::fs::create_dir_all(destination)
        .map_err(|source| ProvisionError::io(destination, source))?;

    let entries = archive.entries().map_err(|error| ProvisionError::Archive {
        path: archive_path.to_path_buf(),
        details: error.to_string(),
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|error| ProvisionError::Archive {
            path: archive_path.to_path_buf(),
            details: error.to_string(),
        })?;
        let kind = entry.header().entry_type();
        if kind.is_symlink()
            || kind.is_hard_link()
            || kind.is_block_special()
            || kind.is_character_special()
            || kind.is_fifo()
        {
            let name = entry.path().map_or_else(
                |_| "<invalid>".to_owned(),
                |path| path.display().to_string(),
            );
            return Err(ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: format!("refusing special archive entry `{name}`"),
            });
        }
        if !entry
            .unpack_in(destination)
            .map_err(|error| ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: error.to_string(),
            })?
        {
            return Err(ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: "archive entry would escape the destination".to_owned(),
            });
        }
    }

    collapse_single_root(destination)
}

fn collapse_single_root(destination: &Path) -> Result<(), ProvisionError> {
    let entries = std::fs::read_dir(destination)
        .map_err(|source| ProvisionError::io(destination, source))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| ProvisionError::io(destination, source))?;
    if entries.len() != 1 {
        return Ok(());
    }
    let root = entries[0].path();
    if !root.is_dir() {
        return Ok(());
    }
    let children = std::fs::read_dir(&root)
        .map_err(|source| ProvisionError::io(&root, source))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| ProvisionError::io(&root, source))?;
    for child in children {
        let target = destination.join(child.file_name());
        std::fs::rename(child.path(), &target)
            .map_err(|source| ProvisionError::io(&target, source))?;
    }
    std::fs::remove_dir(&root).map_err(|source| ProvisionError::io(&root, source))
}

/// Extract one file from a gzipped tar archive.
pub fn extract_tar_gz_entry(
    archive_path: &Path,
    entry_name: &str,
    destination: &Path,
) -> Result<(), ProvisionError> {
    let file = std::fs::File::open(archive_path)
        .map_err(|source| ProvisionError::io(archive_path, source))?;
    let decoder = flate2::read::MultiGzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive.entries().map_err(|error| ProvisionError::Archive {
        path: archive_path.to_path_buf(),
        details: error.to_string(),
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|error| ProvisionError::Archive {
            path: archive_path.to_path_buf(),
            details: error.to_string(),
        })?;
        let path = entry
            .path()
            .map_err(|error| ProvisionError::Archive {
                path: archive_path.to_path_buf(),
                details: error.to_string(),
            })?
            .to_path_buf();
        let matches = path == Path::new(entry_name)
            || path
                .to_string_lossy()
                .trim_start_matches("./")
                .ends_with(entry_name);
        if !matches {
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
        }
        let output = std::fs::File::create(destination)
            .map_err(|source| ProvisionError::io(destination, source))?;
        let mut output = std::io::BufWriter::with_capacity(COPY_BUFFER_SIZE, output);
        std::io::copy(&mut entry, &mut output)
            .map_err(|source| ProvisionError::io(destination, source))?;
        output
            .flush()
            .map_err(|source| ProvisionError::io(destination, source))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o700))
                .map_err(|source| ProvisionError::io(destination, source))?;
        }
        return Ok(());
    }
    Err(ProvisionError::Archive {
        path: archive_path.to_path_buf(),
        details: format!("archive did not contain `{entry_name}`"),
    })
}

pub fn copy_file_atomic(source: &Path, destination: &Path) -> Result<(), ProvisionError> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|source| ProvisionError::io(parent, source))?;
    }
    let temporary = destination.with_extension("part");
    std::fs::copy(source, &temporary)
        .map_err(|source_error| ProvisionError::io(source, source_error))?;
    std::fs::rename(&temporary, destination)
        .map_err(|source| ProvisionError::io(destination, source))
}

pub fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<(), ProvisionError> {
    std::fs::create_dir_all(destination).map_err(|error| ProvisionError::io(destination, error))?;
    let entries = std::fs::read_dir(source).map_err(|error| ProvisionError::io(source, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| ProvisionError::io(source, error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| ProvisionError::io(&entry.path(), error))?;
        if file_type.is_symlink() {
            return Err(ProvisionError::Archive {
                path: entry.path(),
                details: "refusing to copy a symlink from a runtime directory".to_owned(),
            });
        }
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            copy_file_atomic(&entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path =
            std::env::temp_dir().join(format!("bd-archive-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&path).expect("temp dir");
        path
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).expect("zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            writer.start_file(*name, options).expect("zip entry");
            writer.write_all(content).expect("zip write");
        }
        writer.finish().expect("zip finish");
    }

    fn make_tar_gz(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).expect("tar file");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        for (name, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, *name, *content)
                .expect("tar entry");
        }
        builder
            .into_inner()
            .expect("tar finish")
            .finish()
            .expect("gzip finish");
    }

    #[test]
    fn strips_a_single_tar_gz_root() {
        let root = temp_dir("tar");
        let archive = root.join("scrcpy.tar.gz");
        make_tar_gz(
            &archive,
            &[
                ("scrcpy-linux-x86_64-v5.0.1/scrcpy", b"binary"),
                ("scrcpy-linux-x86_64-v5.0.1/scrcpy-server", b"server"),
            ],
        );
        let destination = root.join("out");
        extract_tar_gz(&archive, &destination).expect("extract");
        assert_eq!(
            std::fs::read(destination.join("scrcpy")).expect("scrcpy"),
            b"binary"
        );
        assert!(destination.join("scrcpy-server").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn strips_a_single_zip_root() {
        let root = temp_dir("zip");
        let archive = root.join("image.zip");
        make_zip(
            &archive,
            &[
                ("x86_64/system.img", b"system"),
                ("x86_64/ramdisk.img", b"ramdisk"),
            ],
        );
        let destination = root.join("out");
        extract_zip(&archive, &destination).expect("extract");
        assert_eq!(
            std::fs::read(destination.join("system.img")).expect("system"),
            b"system"
        );
        assert!(destination.join("ramdisk.img").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn strips_a_root_that_has_an_explicit_directory_entry() {
        let root = temp_dir("zip-dir-entry");
        let archive = root.join("image.zip");
        let file = std::fs::File::create(&archive).expect("zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .add_directory("x86_64/", options)
            .expect("directory entry");
        writer
            .start_file("x86_64/system.img", options)
            .expect("file entry");
        writer.write_all(b"system").expect("zip write");
        writer.finish().expect("zip finish");

        let destination = root.join("out");
        extract_zip(&archive, &destination).expect("extract");
        assert_eq!(
            std::fs::read(destination.join("system.img")).expect("system"),
            b"system"
        );
        assert!(!destination.join("x86_64").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn preserves_multiple_roots_when_one_is_an_empty_directory() {
        let root = temp_dir("zip-empty-root");
        let archive = root.join("image.zip");
        let file = std::fs::File::create(&archive).expect("zip file");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.add_directory("a/", options).expect("empty root");
        writer.start_file("b/two.txt", options).expect("file entry");
        writer.write_all(b"two").expect("zip write");
        writer.finish().expect("zip finish");

        let destination = root.join("out");
        extract_zip(&archive, &destination).expect("extract");
        assert!(destination.join("a").is_dir());
        assert!(destination.join("b/two.txt").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn preserves_multiple_roots() {
        let root = temp_dir("multi");
        let archive = root.join("image.zip");
        make_zip(&archive, &[("a/one.txt", b"one"), ("b/two.txt", b"two")]);
        let destination = root.join("out");
        extract_zip(&archive, &destination).expect("extract");
        assert!(destination.join("a/one.txt").is_file());
        assert!(destination.join("b/two.txt").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_parent_traversal() {
        let root = temp_dir("traversal");
        assert!(safe_destination(&root, Path::new("../evil")).is_err());
        assert!(safe_destination(&root, Path::new("/etc/passwd")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn copies_directory_trees() {
        let root = temp_dir("copy");
        let source = root.join("source");
        std::fs::create_dir_all(source.join("share")).expect("source");
        std::fs::write(source.join("share/data.bin"), b"data").expect("data");
        let destination = root.join("destination");
        copy_dir_recursive(&source, &destination).expect("copy");
        assert_eq!(
            std::fs::read(destination.join("share/data.bin")).expect("copied"),
            b"data"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
