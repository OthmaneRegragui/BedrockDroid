//! Private file and directory helpers shared by AVD and run storage.

use crate::error::EmulatorError;
use std::path::Path;

#[cfg(unix)]
pub(crate) fn create_private_dir(path: &Path) -> Result<(), EmulatorError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path).map_err(|source| EmulatorError::io(path, source))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|source| EmulatorError::io(path, source))
}

#[cfg(not(unix))]
pub(crate) fn create_private_dir(path: &Path) -> Result<(), EmulatorError> {
    std::fs::create_dir_all(path).map_err(|source| EmulatorError::io(path, source))
}

#[cfg(unix)]
pub(crate) fn create_private_file(path: &Path) -> Result<std::fs::File, EmulatorError> {
    use std::os::unix::fs::PermissionsExt;
    let file = std::fs::File::create(path).map_err(|source| EmulatorError::io(path, source))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|source| EmulatorError::io(path, source))?;
    Ok(file)
}

#[cfg(not(unix))]
pub(crate) fn create_private_file(path: &Path) -> Result<std::fs::File, EmulatorError> {
    std::fs::File::create(path).map_err(|source| EmulatorError::io(path, source))
}

pub(crate) fn write_private_file(path: &Path, text: &str) -> Result<(), EmulatorError> {
    use std::io::Write as _;
    let mut file = create_private_file(path)?;
    file.write_all(text.as_bytes())
        .map_err(|source| EmulatorError::io(path, source))
}
