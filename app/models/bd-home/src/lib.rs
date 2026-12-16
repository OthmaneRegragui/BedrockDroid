//! Project-local BedrockDroid state and Android isolation guards.
//!
//! BedrockDroid keeps every mutable artifact under one project-local home. The
//! default is `<current directory>/.bedrockdroid`. Android SDK, AVD, and
//! Android Studio locations are treated as read-only foreign state: they are
//! never selected as the home, a runtime, an image, or an import source.

use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Environment variable that selects the project home explicitly.
pub const HOME_ENV: &str = "BEDROCKDROID_HOME";
/// Environment variable that overrides the private ADB server port.
pub const ADB_PORT_ENV: &str = "BEDROCKDROID_ADB_PORT";
/// Default directory name under the current working directory.
pub const DEFAULT_HOME_DIR: &str = ".bedrockdroid";

const ANDROID_ENV_VARS: &[&str] = &[
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_USER_HOME",
    "ANDROID_PREFS_ROOT",
    "ANDROID_AVD_HOME",
    "ANDROID_EMULATOR_HOME",
    "ANDROID_SDK_HOME",
];

const LAYOUT_DIRS: &[&str] = &[
    "runtime",
    "runtime/bin",
    "runtime/share",
    "runtime/alpine-keys",
    "runtime/bootstrap",
    "images",
    "instances",
    "runs",
    "logs",
    "tmp",
    "downloads",
    "sdk",
    "sdk/system-images",
    "avd",
    "android-home",
    "android-user",
    "shared",
];

#[derive(Debug, Error)]
pub enum HomeError {
    #[error("could not determine the current directory: {0}")]
    CurrentDir(#[source] std::io::Error),

    #[error("could not resolve the BedrockDroid home path: {0}")]
    Absolute(#[source] std::io::Error),

    #[error(
        "refusing to use {path} as the BedrockDroid home because it is inside the Android location `{root}`; choose a dedicated project directory"
    )]
    ForbiddenRoot { path: PathBuf, root: PathBuf },

    #[error("refusing to use {path}: it is outside the BedrockDroid home {home}")]
    OutsideHome { path: PathBuf, home: PathBuf },

    #[error("refusing to use {path}: it is inside the Android location `{root}`")]
    ForbiddenSource { path: PathBuf, root: PathBuf },

    #[error(
        "invalid {kind} name `{name}`: use 1-64 characters from A-Z, a-z, 0-9, '.', '_' or '-'"
    )]
    InvalidName { kind: &'static str, name: String },

    #[error("invalid {ADB_PORT_ENV} value `{value}`: {reason}")]
    InvalidAdbPort { value: String, reason: String },

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error(
        "{path} resolves outside the project home; a symlinked BedrockDroid directory is not allowed"
    )]
    EscapingPath { path: PathBuf },

    #[error("expected an existing regular file at {path}")]
    NotAFile { path: PathBuf },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IgnoredAndroidPath {
    /// Environment variable name, or a descriptive label for known locations.
    pub variable: String,
    pub path: PathBuf,
    pub exists: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AndroidEnvironment {
    pub ignored: Vec<IgnoredAndroidPath>,
    pub adb_port: Option<u16>,
}

impl AndroidEnvironment {
    /// Capture Android-related locations from the process environment.
    #[must_use]
    pub fn from_env() -> Self {
        let mut lookup = |name: &str| std::env::var_os(name);
        Self::from_lookup(&mut lookup)
    }

    /// Capture Android locations from an arbitrary lookup, for tests.
    #[must_use]
    pub fn from_lookup(lookup: &mut dyn FnMut(&str) -> Option<OsString>) -> Self {
        let mut ignored = Vec::new();
        for variable in ANDROID_ENV_VARS {
            if let Some(value) = lookup(variable)
                && !value.is_empty()
            {
                let path = PathBuf::from(value);
                ignored.push(IgnoredAndroidPath {
                    variable: (*variable).to_owned(),
                    exists: path.exists(),
                    path,
                });
            }
        }

        if let Some(home) = user_home(lookup) {
            let candidates = [
                ("~/.android", home.join(".android")),
                ("~/.android/avd", home.join(".android").join("avd")),
                ("Android Studio config", home.join(".config").join("Google")),
                ("Android SDK", home.join("Android").join("Sdk")),
                (
                    "Android SDK (macOS)",
                    home.join("Library").join("Android").join("sdk"),
                ),
            ];
            for (label, path) in candidates {
                ignored.push(IgnoredAndroidPath {
                    variable: label.to_owned(),
                    exists: path.exists(),
                    path,
                });
            }
        }

        #[cfg(windows)]
        if let Some(local) = lookup("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            let path = PathBuf::from(local).join("Android").join("Sdk");
            ignored.push(IgnoredAndroidPath {
                variable: "LOCALAPPDATA Android SDK".to_owned(),
                exists: path.exists(),
                path,
            });
        }

        for path in [
            PathBuf::from("/usr/lib/android-sdk"),
            PathBuf::from("/opt/android-sdk"),
            PathBuf::from("/usr/local/lib/android/sdk"),
        ] {
            ignored.push(IgnoredAndroidPath {
                variable: "system Android SDK".to_owned(),
                exists: path.exists(),
                path,
            });
        }

        deduplicate(&mut ignored);

        let adb_port = lookup(ADB_PORT_ENV)
            .and_then(|value| value.to_str().map(str::to_owned))
            .and_then(|value| value.parse::<u16>().ok());

        Self { ignored, adb_port }
    }

    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }
}

fn user_home(lookup: &mut dyn FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(windows)]
    let variable = "USERPROFILE";
    #[cfg(not(windows))]
    let variable = "HOME";
    lookup(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn deduplicate(entries: &mut Vec<IgnoredAndroidPath>) {
    let mut seen: Vec<PathBuf> = Vec::new();
    entries.retain(|entry| {
        let canonical =
            canonicalize_allow_missing(&entry.path).unwrap_or_else(|_| entry.path.clone());
        if seen.iter().any(|known| known == &canonical) {
            return false;
        }
        seen.push(canonical);
        true
    });
}

#[derive(Debug, Clone)]
pub struct Home {
    root: PathBuf,
    ignored: Vec<IgnoredAndroidPath>,
    adb_server_port: u16,
}

impl Home {
    /// Resolve the home from `--home`, `BEDROCKDROID_HOME`, or the current
    /// directory, then reject any location inside a known Android tree.
    pub fn from_env(explicit: Option<&Path>) -> Result<Self, HomeError> {
        let cwd = std::env::current_dir().map_err(HomeError::CurrentDir)?;
        let explicit = explicit
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os(HOME_ENV).map(PathBuf::from));
        let environment = AndroidEnvironment::from_env();
        Self::resolve(explicit.as_deref(), &cwd, &environment)
    }

    /// Pure resolution path used by tests and embedding applications.
    pub fn resolve(
        explicit: Option<&Path>,
        cwd: &Path,
        environment: &AndroidEnvironment,
    ) -> Result<Self, HomeError> {
        let requested = explicit.map_or_else(
            || cwd.join(DEFAULT_HOME_DIR),
            |path| {
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    cwd.join(path)
                }
            },
        );
        let root = std::path::absolute(&requested).map_err(HomeError::Absolute)?;
        let canonical_root = canonicalize_allow_missing(&root).map_err(|source| HomeError::Io {
            path: root.clone(),
            source,
        })?;

        for foreign in &environment.ignored {
            let canonical_foreign =
                canonicalize_allow_missing(&foreign.path).map_err(|source| HomeError::Io {
                    path: foreign.path.clone(),
                    source,
                })?;
            if path_is_within(&canonical_root, &canonical_foreign) {
                return Err(HomeError::ForbiddenRoot {
                    path: root,
                    root: foreign.path.clone(),
                });
            }
        }

        let adb_server_port = match environment.adb_port {
            Some(port) => validate_adb_port(port)?,
            None => default_adb_port(&canonical_root),
        };

        Ok(Self {
            root,
            ignored: environment.ignored.clone(),
            adb_server_port,
        })
    }

    /// Create the complete project-local layout and verify that no component
    /// escapes through a symlink.
    pub fn ensure_layout(&self) -> Result<(), HomeError> {
        create_private_dir(&self.root)?;
        let canonical_root = std::fs::canonicalize(&self.root).map_err(|source| HomeError::Io {
            path: self.root.clone(),
            source,
        })?;

        for relative in LAYOUT_DIRS {
            let path = self.root.join(relative);
            create_private_dir(&path)?;
        }

        for relative in LAYOUT_DIRS {
            let path = self.root.join(relative);
            let canonical = std::fs::canonicalize(&path).map_err(|source| HomeError::Io {
                path: path.clone(),
                source,
            })?;
            if !path_is_within(&canonical, &canonical_root) {
                return Err(HomeError::EscapingPath { path });
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Project-local staging area for files copied to or from the guest.
    #[must_use]
    pub fn shared_dir(&self) -> PathBuf {
        self.root.join("shared")
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    #[must_use]
    pub fn runtime_bin(&self) -> PathBuf {
        self.root.join("runtime").join("bin")
    }

    #[must_use]
    pub fn runtime_share(&self) -> PathBuf {
        self.root.join("runtime").join("share")
    }

    #[must_use]
    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    #[must_use]
    pub fn images_dir(&self) -> PathBuf {
        self.root.join("images")
    }

    #[must_use]
    pub fn instances_dir(&self) -> PathBuf {
        self.root.join("instances")
    }

    #[must_use]
    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    /// Native launcher preferences: renderer and optional post-boot package.
    #[must_use]
    pub fn launcher_settings_path(&self) -> PathBuf {
        self.root.join("launcher-settings.json")
    }

    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    #[must_use]
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    #[must_use]
    pub fn sdk_dir(&self) -> PathBuf {
        self.root.join("sdk")
    }

    #[must_use]
    pub fn avd_dir(&self) -> PathBuf {
        self.root.join("avd")
    }

    #[must_use]
    pub fn android_home(&self) -> PathBuf {
        self.root.join("android-home")
    }

    #[must_use]
    pub fn android_user_home(&self) -> PathBuf {
        self.root.join("android-user")
    }

    #[must_use]
    pub fn adb_server_port(&self) -> u16 {
        self.adb_server_port
    }

    #[must_use]
    pub fn ignored_android_paths(&self) -> &[IgnoredAndroidPath] {
        &self.ignored
    }

    /// Resolve a user-supplied image name inside `images/` and reject path
    /// traversal or symlink escapes.
    pub fn resolve_image(&self, input: &Path) -> Result<PathBuf, HomeError> {
        let images = self.images_dir();
        let candidate = if input.is_absolute() {
            input.to_path_buf()
        } else {
            let mut components = input.components();
            match (components.next(), components.next()) {
                (Some(std::path::Component::Normal(name)), None) => {
                    validate_name("image", &name.to_string_lossy())?;
                    images.join(name)
                }
                _ => images.join(input),
            }
        };
        self.ensure_inside(&candidate, &images)
    }

    /// Resolve a run-directory name under `runs/`. The QEMU layer creates a
    /// unique subdirectory inside this root for each run.
    pub fn resolve_run_root(&self, name: Option<&str>) -> Result<PathBuf, HomeError> {
        let runs = self.runs_dir();
        match name {
            None => Ok(runs),
            Some(name) => {
                validate_name("run directory", name)?;
                self.ensure_inside(&runs.join(name), &runs)
            }
        }
    }

    /// Reject a path that points at any known Android SDK, AVD, or Android
    /// Studio location. Used before importing a local tool or image.
    pub fn ensure_not_android_path(&self, path: &Path) -> Result<PathBuf, HomeError> {
        let canonical = std::fs::canonicalize(path).map_err(|source| HomeError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        for foreign in &self.ignored {
            let canonical_foreign =
                canonicalize_allow_missing(&foreign.path).map_err(|source| HomeError::Io {
                    path: foreign.path.clone(),
                    source,
                })?;
            if path_is_within(&canonical, &canonical_foreign) {
                return Err(HomeError::ForbiddenSource {
                    path: path.to_path_buf(),
                    root: foreign.path.clone(),
                });
            }
        }
        Ok(canonical)
    }

    pub fn ensure_existing_file(&self, path: &Path) -> Result<PathBuf, HomeError> {
        let canonical = std::fs::canonicalize(path).map_err(|source| HomeError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if !canonical.is_file() {
            return Err(HomeError::NotAFile { path: canonical });
        }
        Ok(canonical)
    }

    /// Resolve a path and prove that it is inside `allowed_root`.
    pub fn ensure_inside(&self, path: &Path, allowed_root: &Path) -> Result<PathBuf, HomeError> {
        let canonical = canonicalize_allow_missing(path).map_err(|source| HomeError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let canonical_root =
            canonicalize_allow_missing(allowed_root).map_err(|source| HomeError::Io {
                path: allowed_root.to_path_buf(),
                source,
            })?;
        if !path_is_within(&canonical, &canonical_root) {
            return Err(HomeError::OutsideHome {
                path: canonical,
                home: canonical_root,
            });
        }
        Ok(canonical)
    }
}

fn validate_adb_port(port: u16) -> Result<u16, HomeError> {
    if port < 1024 {
        return Err(HomeError::InvalidAdbPort {
            value: port.to_string(),
            reason: "privileged ports are not allowed".to_owned(),
        });
    }
    if port == 5037 {
        return Err(HomeError::InvalidAdbPort {
            value: port.to_string(),
            reason: "5037 is the shared Android Studio ADB server port".to_owned(),
        });
    }
    Ok(port)
}

/// Stable project-local ADB port in the unprivileged range, never 5037.
#[must_use]
pub fn default_adb_port(root: &Path) -> u16 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in root.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let port = 20_000 + (hash % 10_000) as u16;
    if port == 5037 { port + 1 } else { port }
}

pub fn validate_name(kind: &'static str, name: &str) -> Result<(), HomeError> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        });
    if valid {
        Ok(())
    } else {
        Err(HomeError::InvalidName {
            kind,
            name: name.to_owned(),
        })
    }
}

/// True when `candidate` is the same path as `root` or a descendant.
#[must_use]
pub fn path_is_within(candidate: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let candidate = candidate.to_string_lossy().to_ascii_lowercase();
        let root = root.to_string_lossy().to_ascii_lowercase();
        let candidate = Path::new(&candidate);
        let root = Path::new(&root);
        candidate.starts_with(root)
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(root)
    }
}

/// Canonicalize the longest existing prefix while preserving missing trailing
/// components. This catches symlink escapes for paths that do not exist yet.
pub fn canonicalize_allow_missing(path: &Path) -> Result<PathBuf, std::io::Error> {
    let absolute = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut current = absolute.as_path();
    loop {
        match std::fs::canonicalize(current) {
            Ok(mut canonical) => {
                for component in missing.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = current.file_name() else {
                    return Err(error);
                };
                missing.push(name.to_os_string());
                let Some(parent) = current.parent() else {
                    return Err(error);
                };
                current = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> Result<(), HomeError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path).map_err(|source| HomeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|source| {
        HomeError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> Result<(), HomeError> {
    std::fs::create_dir_all(path).map_err(|source| HomeError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempTree(PathBuf);

    impl TempTree {
        fn new(name: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "bd-home-{name}-{}-{stamp}-{id}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("temp tree");
            Self(path)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn environment_with(entries: &[(&str, PathBuf)]) -> AndroidEnvironment {
        AndroidEnvironment {
            ignored: entries
                .iter()
                .map(|(variable, path)| IgnoredAndroidPath {
                    variable: (*variable).to_owned(),
                    path: path.clone(),
                    exists: path.exists(),
                })
                .collect(),
            adb_port: None,
        }
    }

    #[test]
    fn defaults_to_project_local_home() {
        let tree = TempTree::new("default");
        let home = Home::resolve(None, &tree.0, &AndroidEnvironment::empty()).expect("home");
        assert_eq!(home.root(), tree.0.join(DEFAULT_HOME_DIR).as_path());
        assert_ne!(home.adb_server_port(), 5037);
    }

    #[test]
    fn rejects_home_inside_android_avd() {
        let tree = TempTree::new("forbidden");
        let avd = tree.0.join(".android").join("avd");
        std::fs::create_dir_all(&avd).expect("avd");
        let environment = environment_with(&[("ANDROID_AVD_HOME", avd.clone())]);
        let error = Home::resolve(Some(&avd.join("project")), &tree.0, &environment)
            .expect_err("must reject");
        assert!(matches!(error, HomeError::ForbiddenRoot { .. }));
    }

    #[test]
    fn creates_private_layout_and_rejects_escapes() {
        let tree = TempTree::new("layout");
        let home = Home::resolve(
            Some(&tree.0.join("project")),
            &tree.0,
            &AndroidEnvironment::empty(),
        )
        .expect("home");
        home.ensure_layout().expect("layout");
        home.ensure_layout().expect("idempotent");
        assert!(home.images_dir().is_dir());
        assert!(home.runs_dir().is_dir());
        assert!(home.shared_dir().is_dir());
        assert!(home.resolve_image(Path::new("smoke.raw")).is_ok());
        let escape = home
            .resolve_image(Path::new("../escape.raw"))
            .expect_err("must escape");
        assert!(matches!(escape, HomeError::OutsideHome { .. }));
    }

    #[test]
    fn validates_names() {
        assert!(validate_name("image", "smoke.raw").is_ok());
        assert!(validate_name("image", "").is_err());
        assert!(validate_name("image", "..").is_err());
        assert!(validate_name("image", "-rf").is_err());
        assert!(validate_name("image", "a/b").is_err());
        assert!(validate_name("image", &"a".repeat(65)).is_err());
    }

    #[test]
    fn path_containment_is_component_wise() {
        assert!(path_is_within(
            Path::new("/home/user/.android/avd/x"),
            Path::new("/home/user/.android")
        ));
        assert!(!path_is_within(
            Path::new("/home/user/.android2/x"),
            Path::new("/home/user/.android")
        ));
        assert!(path_is_within(
            Path::new("/home/user/.android"),
            Path::new("/home/user/.android")
        ));
    }

    #[test]
    fn rejects_imports_from_android_locations() {
        let tree = TempTree::new("import");
        let sdk = tree.0.join("Android").join("Sdk");
        let adb = sdk.join("platform-tools").join("adb");
        std::fs::create_dir_all(adb.parent().expect("parent")).expect("sdk");
        std::fs::write(&adb, b"adb").expect("adb");
        let environment = environment_with(&[("ANDROID_HOME", sdk.clone())]);
        let home =
            Home::resolve(Some(&tree.0.join("project")), &tree.0, &environment).expect("home");
        let error = home.ensure_not_android_path(&adb).expect_err("must reject");
        assert!(matches!(error, HomeError::ForbiddenSource { .. }));
    }

    #[test]
    fn rejects_shared_adb_port() {
        let tree = TempTree::new("port");
        let mut environment = AndroidEnvironment::empty();
        environment.adb_port = Some(5037);
        let error = Home::resolve(Some(&tree.0.join("project")), &tree.0, &environment)
            .expect_err("must reject");
        assert!(matches!(error, HomeError::InvalidAdbPort { .. }));
    }
}
