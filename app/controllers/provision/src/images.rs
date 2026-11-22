use crate::archive;
use crate::{ProvisionError, ensure_absent};
use bd_home::Home;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct LocalImage {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub sparse: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportedImage {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub source: PathBuf,
}

const DEFAULT_SIZE_GIB: u64 = 16;

/// Create a sparse raw disk image under the project images directory.
///
/// This is a blank disk. It does not contain Android and is only suitable for
/// proving the QEMU lifecycle.
pub fn create_blank_image(
    home: &Home,
    name: &str,
    size_gib: u64,
    force: bool,
) -> Result<LocalImage, ProvisionError> {
    home.ensure_layout()?;
    if size_gib == 0 {
        return Err(ProvisionError::Metadata(
            "image size must be at least 1 GiB".to_owned(),
        ));
    }
    let path = home.resolve_image(Path::new(name))?;
    ensure_absent(&path, force)?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }

    let file = std::fs::File::create(&path).map_err(|source| ProvisionError::io(&path, source))?;
    let size_bytes = size_gib
        .checked_mul(1024 * 1024 * 1024)
        .ok_or_else(|| ProvisionError::Metadata("image size overflow".to_owned()))?;
    file.set_len(size_bytes)
        .map_err(|source| ProvisionError::io(&path, source))?;
    file.sync_all()
        .map_err(|source| ProvisionError::io(&path, source))?;

    Ok(LocalImage {
        name: name.to_owned(),
        path,
        size_bytes,
        sparse: true,
    })
}

/// Import an existing local image into the project images directory.
pub fn import_image(
    home: &Home,
    name: &str,
    source: &Path,
    force: bool,
) -> Result<ImportedImage, ProvisionError> {
    home.ensure_layout()?;
    let source = home.ensure_not_android_path(source)?;
    home.ensure_existing_file(&source)?;
    let target = home.resolve_image(Path::new(name))?;
    ensure_absent(&target, force)?;
    archive::copy_file_atomic(&source, &target)?;
    let size_bytes = std::fs::metadata(&target)
        .map_err(|error| ProvisionError::io(&target, error))?
        .len();
    if size_bytes == 0 {
        let _ = std::fs::remove_file(&target);
        return Err(ProvisionError::Metadata(format!(
            "imported image {} is empty",
            source.display()
        )));
    }
    Ok(ImportedImage {
        name: name.to_owned(),
        path: target,
        size_bytes,
        source,
    })
}

/// List regular files in the project images directory.
pub fn list_images(home: &Home) -> Result<Vec<LocalImage>, ProvisionError> {
    let images = home.images_dir();
    if !images.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&images).map_err(|source| ProvisionError::io(&images, source))? {
        let entry = entry.map_err(|source| ProvisionError::io(&images, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| ProvisionError::io(&entry.path(), source))?;
        if !file_type.is_file() {
            continue;
        }
        let metadata = entry
            .metadata()
            .map_err(|source| ProvisionError::io(&entry.path(), source))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push(LocalImage {
            name,
            path: entry.path(),
            size_bytes: metadata.len(),
            #[cfg(unix)]
            sparse: {
                use std::os::unix::fs::MetadataExt;
                metadata.blocks() * 512 < metadata.len()
            },
            #[cfg(not(unix))]
            sparse: false,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

#[must_use]
pub fn default_size_gib() -> u64 {
    DEFAULT_SIZE_GIB
}

#[cfg(test)]
mod tests {
    use super::*;
    use bd_home::AndroidEnvironment;

    fn temp_home(name: &str) -> (PathBuf, Home) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let tree =
            std::env::temp_dir().join(format!("bd-images-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&tree).expect("temp tree");
        let home = Home::resolve(
            Some(&tree.join("project")),
            &tree,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        (tree, home)
    }

    #[test]
    fn creates_and_lists_a_sparse_image() {
        let (tree, home) = temp_home("create");
        let image = create_blank_image(&home, "smoke.raw", 1, false).expect("create");
        assert_eq!(image.size_bytes, 1024 * 1024 * 1024);
        assert!(image.path.is_file());
        let listed = list_images(&home).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "smoke.raw");
        assert!(create_blank_image(&home, "smoke.raw", 1, false).is_err());
        create_blank_image(&home, "smoke.raw", 2, true).expect("replace");
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn rejects_name_traversal() {
        let (tree, home) = temp_home("traversal");
        assert!(create_blank_image(&home, "../escape.raw", 1, false).is_err());
        assert!(create_blank_image(&home, "", 1, false).is_err());
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn imports_a_local_file() {
        let (tree, home) = temp_home("import");
        let source = tree.join("disk.raw");
        std::fs::write(&source, vec![7u8; 4096]).expect("source");
        let imported = import_image(&home, "imported.raw", &source, false).expect("import");
        assert_eq!(imported.size_bytes, 4096);
        assert!(imported.path.is_file());
        let _ = std::fs::remove_dir_all(tree);
    }
}
