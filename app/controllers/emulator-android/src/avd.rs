//! AVD specifications, configuration files, and project-local AVD management.

use crate::error::EmulatorError;
use crate::fs::{create_private_dir, write_private_file};
use crate::resolution;
use crate::{
    DEFAULT_CPUS, DEFAULT_DENSITY, DEFAULT_DISK_GIB, DEFAULT_HEIGHT, DEFAULT_MEMORY_MIB,
    DEFAULT_WIDTH,
};
use bd_home::{Home, validate_name};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuMode {
    /// Let the emulator choose the fastest working renderer. On a desktop host
    /// this normally selects the host GPU.
    #[default]
    Auto,
    /// Host GPU drivers for OpenGL and Vulkan.
    Host,
    /// ANGLE with the SwiftShader backend: software GLES plus SwiftShader
    /// Vulkan. This is the conservative fallback for unstable host drivers.
    Swangle,
    /// SwiftShader software rendering for both GLES and Vulkan.
    #[serde(rename = "swiftshader")]
    SwiftShader,
    /// Mesa Lavapipe software Vulkan with a software GLES backend.
    Lavapipe,
    /// The Android Emulator's default software renderer.
    Software,
}

impl GpuMode {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Host,
        Self::Swangle,
        Self::SwiftShader,
        Self::Lavapipe,
        Self::Software,
    ];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Host => "host",
            Self::Swangle => "swangle",
            Self::SwiftShader => "swiftshader",
            Self::Lavapipe => "lavapipe",
            Self::Software => "software",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (recommended)",
            Self::Host => "Host GPU (OpenGL / Vulkan)",
            Self::Swangle => "ANGLE + SwiftShader",
            Self::SwiftShader => "SwiftShader",
            Self::Lavapipe => "Lavapipe (Vulkan)",
            Self::Software => "Software",
        }
    }

    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => "Let the emulator pick the fastest working path; normally the host GPU.",
            Self::Host => {
                "Use the host's OpenGL and Vulkan drivers. Fastest when those drivers are stable."
            }
            Self::Swangle => "ANGLE over SwiftShader: software GLES plus SwiftShader Vulkan.",
            Self::SwiftShader => "Google's software renderer for GLES and Vulkan.",
            Self::Lavapipe => "Mesa Lavapipe software Vulkan with a software GLES backend.",
            Self::Software => "The emulator's default software renderer; the slowest option.",
        }
    }

    /// Parse a `hw.gpu.mode` value, including legacy SwiftShader spellings.
    #[must_use]
    pub fn from_id(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "host" => Some(Self::Host),
            "swangle" | "angle" | "angle_indirect" => Some(Self::Swangle),
            "swiftshader" | "swiftshader_indirect" => Some(Self::SwiftShader),
            "lavapipe" => Some(Self::Lavapipe),
            "software" => Some(Self::Software),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvdSpec {
    pub name: String,
    pub api: String,
    pub tag: String,
    pub abi: String,
    pub memory_mib: u32,
    pub cpus: u8,
    pub width: u32,
    pub height: u32,
    pub density: u32,
    pub disk_gib: u32,
    /// Initial screen orientation written as `hw.initialOrientation`.
    pub orientation: String,
    /// Renderer recorded as `hw.gpu.mode`; a launch-level `-gpu` still wins.
    pub gpu: GpuMode,
    /// Android package started after boot, stored in `bd.autoRunPackage`.
    pub auto_run_package: String,
}

impl Default for AvdSpec {
    fn default() -> Self {
        Self {
            name: "bd-api29".to_owned(),
            api: "29".to_owned(),
            tag: "google_apis_playstore".to_owned(),
            abi: "x86_64".to_owned(),
            memory_mib: DEFAULT_MEMORY_MIB,
            cpus: DEFAULT_CPUS,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            density: DEFAULT_DENSITY,
            disk_gib: DEFAULT_DISK_GIB,
            orientation: "portrait".to_owned(),
            gpu: GpuMode::Auto,
            auto_run_package: String::new(),
        }
    }
}

impl AvdSpec {
    pub fn validate(&self) -> Result<(), EmulatorError> {
        validate_name("AVD", &self.name)?;
        if !valid_api(&self.api) {
            return Err(EmulatorError::Invalid(format!(
                "API level `{}` must contain digits and dots only",
                self.api
            )));
        }
        if !matches!(self.tag.as_str(), "google_apis" | "google_apis_playstore") {
            return Err(EmulatorError::Invalid(format!(
                "tag `{}` is not an official Google APIs or Google Play tag",
                self.tag
            )));
        }
        if !valid_abi(&self.abi) {
            return Err(EmulatorError::Invalid(format!(
                "ABI `{}` contains unsupported characters",
                self.abi
            )));
        }
        if !(256..=131_072).contains(&self.memory_mib) {
            return Err(EmulatorError::Invalid(
                "memory must be between 256 and 131072 MiB".to_owned(),
            ));
        }
        if !(1..=64).contains(&self.cpus) {
            return Err(EmulatorError::Invalid(
                "vCPU count must be between 1 and 64".to_owned(),
            ));
        }
        if !(320..=4096).contains(&self.width) || !(320..=4096).contains(&self.height) {
            return Err(EmulatorError::Invalid(
                "display dimensions must be between 320 and 4096 pixels".to_owned(),
            ));
        }
        if !(120..=640).contains(&self.density) {
            return Err(EmulatorError::Invalid(
                "display density must be between 120 and 640 dpi".to_owned(),
            ));
        }
        if !(1..=64).contains(&self.disk_gib) {
            return Err(EmulatorError::Invalid(
                "data partition size must be between 1 and 64 GiB".to_owned(),
            ));
        }
        if !matches!(self.orientation.as_str(), "portrait" | "landscape") {
            return Err(EmulatorError::Invalid(format!(
                "orientation `{}` must be portrait or landscape",
                self.orientation
            )));
        }
        let package = self.auto_run_package.trim();
        if !package.is_empty() && !android_adb::valid_package_name(package) {
            return Err(EmulatorError::Invalid(format!(
                "auto-run package `{package}` is not a valid Android package name"
            )));
        }
        Ok(())
    }

    /// Panel size that makes `hw.initialOrientation` effective. The emulator
    /// derives the initial orientation from the wide and tall axes of the
    /// panel, so a "landscape" AVD configured as 1080x1920 silently boots in
    /// portrait and later undoes guest-side rotation requests.
    #[must_use]
    pub fn panel_dimensions(&self) -> (u32, u32) {
        let wide = self.width.max(self.height);
        let tall = self.width.min(self.height);
        if self.orientation == "landscape" {
            (wide, tall)
        } else {
            (tall, wide)
        }
    }

    /// Store the panel dimensions in the order selected by `orientation`.
    pub fn normalize_panel(&mut self) {
        (self.width, self.height) = self.panel_dimensions();
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Avd {
    pub spec: AvdSpec,
    pub directory: PathBuf,
    pub ini: PathBuf,
    pub image: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct AvdSummary {
    pub name: String,
    pub directory: PathBuf,
    pub ini: PathBuf,
    pub api: Option<String>,
    pub tag: Option<String>,
    pub abi: Option<String>,
    pub memory_mib: Option<u32>,
    pub cpus: Option<u8>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub density: Option<u32>,
    pub disk_gib: Option<u32>,
    pub orientation: Option<String>,
    pub gpu: Option<GpuMode>,
    pub auto_run_package: Option<String>,
}

#[derive(Deserialize)]
struct ImageManifest {
    backend: Option<String>,
}

/// Create a project-local AVD after proving the image was installed by the
/// official-image flow for the Android Emulator backend.
pub fn create_avd(home: &Home, spec: &AvdSpec, force: bool) -> Result<Avd, EmulatorError> {
    spec.validate()?;
    let mut spec = spec.clone();
    spec.normalize_panel();
    let spec = &spec;
    home.ensure_layout()?;
    let image = check_image(home, spec)?;
    let avd_root = home.avd_dir();
    let directory = avd_root.join(format!("{}.avd", spec.name));
    let ini = avd_root.join(format!("{}.ini", spec.name));
    if (directory.exists() || ini.exists()) && !force {
        return Err(EmulatorError::AvdExists {
            name: spec.name.clone(),
            path: directory,
        });
    }
    if directory.exists() {
        home.ensure_inside(&directory, &avd_root)?;
        std::fs::remove_dir_all(&directory)
            .map_err(|source| EmulatorError::io(&directory, source))?;
    }
    if ini.exists() {
        home.ensure_inside(&ini, &avd_root)?;
        std::fs::remove_file(&ini).map_err(|source| EmulatorError::io(&ini, source))?;
    }

    create_private_dir(&directory)?;
    if directory.to_str().is_none() {
        return Err(EmulatorError::Invalid(
            "the AVD path is not valid UTF-8".to_owned(),
        ));
    }
    write_private_file(&directory.join("config.ini"), &avd_config_text(spec))?;
    write_private_file(&ini, &avd_ini_text(spec, &directory))?;

    Ok(Avd {
        spec: spec.clone(),
        directory,
        ini,
        image,
    })
}

/// Rewrite an existing project-local AVD in place.
///
/// The AVD directory and its user data are preserved; only `config.ini` and
/// the pointing `.ini` file are replaced. The name may not change.
pub fn update_avd(home: &Home, name: &str, spec: &AvdSpec) -> Result<Avd, EmulatorError> {
    validate_name("AVD", name)?;
    if spec.name != name {
        return Err(EmulatorError::Invalid(
            "the AVD name cannot be changed while editing an installation".to_owned(),
        ));
    }
    spec.validate()?;
    let mut spec = spec.clone();
    spec.normalize_panel();
    let spec = &spec;
    home.ensure_layout()?;
    let avd_root = home.avd_dir();
    let directory = avd_root.join(format!("{name}.avd"));
    let ini = avd_root.join(format!("{name}.ini"));
    if !directory.is_dir() || !ini.is_file() {
        return Err(EmulatorError::AvdNotFound {
            name: name.to_owned(),
            root: avd_root,
        });
    }
    let directory = home.ensure_inside(&directory, &avd_root)?;
    let ini = home.ensure_inside(&ini, &avd_root)?;
    let image = check_image(home, spec)?;
    write_private_file(&directory.join("config.ini"), &avd_config_text(spec))?;
    write_private_file(&ini, &avd_ini_text(spec, &directory))?;
    Ok(Avd {
        spec: spec.clone(),
        directory,
        ini,
        image,
    })
}

/// Update only the BedrockDroid launch parameters of an existing AVD.
///
/// `config.ini` is rewritten in place, so the Android hardware configuration and
/// user data are untouched. Only the provided parameters change.
pub fn set_avd_launch_params(
    home: &Home,
    name: &str,
    auto_run_package: Option<&str>,
) -> Result<(), EmulatorError> {
    use std::fmt::Write as _;

    validate_name("AVD", name)?;
    if let Some(package) = auto_run_package {
        let package = package.trim();
        if !package.is_empty() && !android_adb::valid_package_name(package) {
            return Err(EmulatorError::Invalid(format!(
                "auto-run package `{package}` is not a valid Android package name"
            )));
        }
    }
    let avd_root = home.avd_dir();
    let config_path = avd_root.join(format!("{name}.avd")).join("config.ini");
    if !config_path.is_file() {
        return Err(EmulatorError::AvdNotFound {
            name: name.to_owned(),
            root: avd_root,
        });
    }
    let config_path = home.ensure_inside(&config_path, &avd_root)?;
    let text = std::fs::read_to_string(&config_path)
        .map_err(|source| EmulatorError::io(&config_path, source))?;

    let mut seen = false;
    let mut rewritten = String::with_capacity(text.len() + 48);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("bd.autoRunPackage=") {
            seen = true;
            if let Some(package) = auto_run_package {
                let _ = writeln!(rewritten, "bd.autoRunPackage={}", package.trim());
                continue;
            }
        } else if trimmed.starts_with("bd.fullscreen=") || trimmed.starts_with("bd.autoFullscreen=")
        {
            // Drop keys left by the removed fullscreen launch option.
            continue;
        }
        rewritten.push_str(line);
        rewritten.push('\n');
    }
    if let Some(package) = auto_run_package
        && !seen
    {
        let _ = writeln!(rewritten, "bd.autoRunPackage={}", package.trim());
    }
    write_private_file(&config_path, &rewritten)
}

/// Rewrite only `hw.lcd.*` in an existing AVD, preserving user data and every
/// other hardware setting. The stored panel axes follow the AVD's orientation.
pub fn set_avd_resolution(
    home: &Home,
    name: &str,
    width: u32,
    height: u32,
    density: u32,
) -> Result<AvdSummary, EmulatorError> {
    use std::fmt::Write as _;

    validate_name("AVD", name)?;
    resolution::validate_dimensions(width, height)?;
    if !(120..=640).contains(&density) {
        return Err(EmulatorError::Invalid(
            "display density must be between 120 and 640 dpi".to_owned(),
        ));
    }
    let avd_root = home.avd_dir();
    let config_path = avd_root.join(format!("{name}.avd")).join("config.ini");
    if !config_path.is_file() {
        return Err(EmulatorError::AvdNotFound {
            name: name.to_owned(),
            root: avd_root,
        });
    }
    let config_path = home.ensure_inside(&config_path, &avd_root)?;
    let text = std::fs::read_to_string(&config_path)
        .map_err(|source| EmulatorError::io(&config_path, source))?;
    let config = parse_ini(&text);
    let orientation = config
        .get("hw.initialOrientation")
        .map_or("portrait", String::as_str);
    let (width, height) = resolution::orient_panel(width, height, orientation);

    let mut width_seen = false;
    let mut height_seen = false;
    let mut density_seen = false;
    let mut rewritten = String::with_capacity(text.len() + 48);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("hw.lcd.width=") {
            width_seen = true;
            let _ = writeln!(rewritten, "hw.lcd.width={width}");
        } else if trimmed.starts_with("hw.lcd.height=") {
            height_seen = true;
            let _ = writeln!(rewritten, "hw.lcd.height={height}");
        } else if trimmed.starts_with("hw.lcd.density=") {
            density_seen = true;
            let _ = writeln!(rewritten, "hw.lcd.density={density}");
        } else {
            rewritten.push_str(line);
            rewritten.push('\n');
        }
    }
    if !width_seen {
        let _ = writeln!(rewritten, "hw.lcd.width={width}");
    }
    if !height_seen {
        let _ = writeln!(rewritten, "hw.lcd.height={height}");
    }
    if !density_seen {
        let _ = writeln!(rewritten, "hw.lcd.density={density}");
    }
    write_private_file(&config_path, &rewritten)?;

    list_avds(home)?
        .into_iter()
        .find(|avd| avd.name == name)
        .ok_or_else(|| EmulatorError::AvdNotFound {
            name: name.to_owned(),
            root: home.avd_dir(),
        })
}

///
/// Both the `.ini` pointer and the `.avd` directory are removed from the
/// project AVD home. Missing entries are reported instead of ignored.
pub fn delete_avd(home: &Home, name: &str) -> Result<(), EmulatorError> {
    validate_name("AVD", name)?;
    let avd_root = home.avd_dir();
    let ini = avd_root.join(format!("{name}.ini"));
    let directory = avd_root.join(format!("{name}.avd"));
    let mut removed = false;

    if ini.is_file() {
        let ini = home.ensure_inside(&ini, &avd_root)?;
        std::fs::remove_file(&ini).map_err(|source| EmulatorError::io(&ini, source))?;
        removed = true;
    }
    if directory.is_dir() {
        let directory = home.ensure_inside(&directory, &avd_root)?;
        std::fs::remove_dir_all(&directory)
            .map_err(|source| EmulatorError::io(&directory, source))?;
        removed = true;
    }

    if removed {
        Ok(())
    } else {
        Err(EmulatorError::AvdNotFound {
            name: name.to_owned(),
            root: avd_root,
        })
    }
}

fn check_image(home: &Home, spec: &AvdSpec) -> Result<PathBuf, EmulatorError> {
    let image = home
        .sdk_dir()
        .join("system-images")
        .join(format!("android-{}", spec.api))
        .join(&spec.tag)
        .join(&spec.abi);
    if !image.is_dir() {
        return Err(EmulatorError::Image(format!(
            "{} is missing; install it with `bdctl android install --api {} --tag {} --abi {} --accept-license`",
            image.display(),
            spec.api,
            tag_display_id(&spec.tag),
            spec.abi
        )));
    }

    let manifest_path = image.join("provision.json");
    if !manifest_path.is_file() {
        return Err(EmulatorError::Image(format!(
            "{} has no provision.json; only images installed by `bdctl android install` are accepted",
            image.display()
        )));
    }
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|source| EmulatorError::io(&manifest_path, source))?;
    let manifest: ImageManifest = serde_json::from_str(&text).map_err(|error| {
        EmulatorError::Image(format!(
            "invalid image manifest {}: {error}",
            manifest_path.display()
        ))
    })?;
    if manifest.backend.as_deref() != Some("android-emulator") {
        return Err(EmulatorError::Image(format!(
            "{} is not marked for the android-emulator backend",
            image.display()
        )));
    }
    for required in ["system.img", "ramdisk.img"] {
        if !image.join(required).is_file() {
            return Err(EmulatorError::Image(format!(
                "{} is missing {required}",
                image.display()
            )));
        }
    }
    if !image.join("kernel-ranchu").is_file() && !image.join("kernel-qemu").is_file() {
        return Err(EmulatorError::Image(format!(
            "{} is missing kernel-ranchu/kernel-qemu",
            image.display()
        )));
    }
    Ok(image)
}

fn tag_display_id(tag: &str) -> &str {
    match tag {
        "google_apis" => "google-apis",
        "google_apis_playstore" => "google-play",
        other => other,
    }
}

fn valid_api(api: &str) -> bool {
    !api.is_empty()
        && api.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
}

fn valid_abi(abi: &str) -> bool {
    !abi.is_empty()
        && abi
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

pub(crate) fn avd_config_text(spec: &AvdSpec) -> String {
    let play_store = spec.tag == "google_apis_playstore";
    let (width, height) = spec.panel_dimensions();
    format!(
        "avd.ini.encoding=UTF-8\n\
         AvdId={name}\n\
         avd.ini.displayname=BedrockDroid {name}\n\
         abi.type={abi}\n\
         hw.cpu.arch={arch}\n\
         hw.cpu.ncore={cpus}\n\
         hw.ramSize={memory}\n\
         vm.heapSize=512\n\
         disk.dataPartition.size={disk}G\n\
         image.sysdir.1=system-images/android-{api}/{tag}/{abi}/\n\
         tag.id={tag}\n\
         tag.display={tag_display}\n\
         PlayStore.enabled={play_store}\n\
         hw.lcd.density={density}\n\
         hw.lcd.width={width}\n\
         hw.lcd.height={height}\n\
         hw.initialOrientation={orientation}\n\
         hw.gpu.enabled=yes\n\
         hw.gpu.mode={gpu}\n\
         hw.keyboard=yes\n\
         hw.mainKeys=no\n\
         hw.audioInput=no\n\
         hw.audioOutput=yes\n\
         showDeviceFrame=no\n\
         bd.autoRunPackage={auto_run}\n",
        name = spec.name,
        abi = spec.abi,
        arch = cpu_arch(&spec.abi),
        cpus = spec.cpus,
        memory = spec.memory_mib,
        disk = spec.disk_gib,
        api = spec.api,
        tag = spec.tag,
        tag_display = if play_store {
            "Google Play"
        } else {
            "Google APIs"
        },
        play_store = play_store,
        density = spec.density,
        width = width,
        height = height,
        orientation = spec.orientation,
        gpu = spec.gpu.id(),
        auto_run = spec.auto_run_package.trim(),
    )
}

/// Older AVDs may store a portrait panel together with
/// `hw.initialOrientation=landscape`. The emulator silently treats that as
/// portrait and reverts guest rotation after boot, so align the panel axes
/// before starting the AVD.
pub(crate) fn align_avd_panel_orientation(home: &Home, name: &str) -> Result<(), EmulatorError> {
    let config_path = home
        .avd_dir()
        .join(format!("{name}.avd"))
        .join("config.ini");
    align_panel_orientation_file(&config_path)
}

pub(crate) fn align_panel_orientation_file(config_path: &Path) -> Result<(), EmulatorError> {
    use std::fmt::Write as _;

    let text = std::fs::read_to_string(config_path)
        .map_err(|source| EmulatorError::io(config_path, source))?;
    let config = parse_ini(&text);
    let Some(width) = config
        .get("hw.lcd.width")
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return Ok(());
    };
    let Some(height) = config
        .get("hw.lcd.height")
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return Ok(());
    };
    let landscape = config
        .get("hw.initialOrientation")
        .is_some_and(|value| value.trim() == "landscape");
    let needs_swap = if landscape {
        width < height
    } else {
        width > height
    };
    if !needs_swap {
        return Ok(());
    }
    let mut rewritten = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("hw.lcd.width=") {
            let _ = write!(rewritten, "hw.lcd.width={height}");
        } else if trimmed.starts_with("hw.lcd.height=") {
            let _ = write!(rewritten, "hw.lcd.height={width}");
        } else {
            rewritten.push_str(line);
        }
        rewritten.push('\n');
    }
    write_private_file(config_path, &rewritten)
}

fn avd_ini_text(spec: &AvdSpec, directory: &Path) -> String {
    format!(
        "avd.ini.encoding=UTF-8\n\
         path={path}\n\
         path.rel=avd/{name}.avd\n\
         target=android-{api}\n",
        path = directory.display(),
        name = spec.name,
        api = spec.api,
    )
}

fn cpu_arch(abi: &str) -> &'static str {
    match abi {
        "arm64-v8a" => "arm64",
        "armeabi-v7a" => "arm",
        "x86" => "x86",
        _ => "x86_64",
    }
}

/// List only AVDs whose `.ini` and directory resolve inside the project AVD
/// home. Foreign AVDs are never enumerated.
pub fn list_avds(home: &Home) -> Result<Vec<AvdSummary>, EmulatorError> {
    let avd_root = home.avd_dir();
    if !avd_root.is_dir() {
        return Ok(Vec::new());
    }
    let entries =
        std::fs::read_dir(&avd_root).map_err(|source| EmulatorError::io(&avd_root, source))?;
    let mut avds = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| EmulatorError::io(&avd_root, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| EmulatorError::io(&entry.path(), source))?;
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".ini"))
            .map(str::to_owned)
        else {
            continue;
        };
        if validate_name("AVD", &name).is_err() {
            continue;
        }
        let text =
            std::fs::read_to_string(&path).map_err(|source| EmulatorError::io(&path, source))?;
        let ini = parse_ini(&text);
        let Some(relative) = ini.get("path") else {
            continue;
        };
        let directory = PathBuf::from(relative);
        if !directory.is_dir() {
            continue;
        }
        let Ok(directory) = home.ensure_inside(&directory, &avd_root) else {
            continue;
        };
        let config_path = directory.join("config.ini");
        let config = if config_path.is_file() {
            let text = std::fs::read_to_string(&config_path)
                .map_err(|source| EmulatorError::io(&config_path, source))?;
            parse_ini(&text)
        } else {
            BTreeMap::new()
        };
        avds.push(AvdSummary {
            name,
            directory,
            ini: path,
            api: config
                .get("target")
                .or_else(|| ini.get("target"))
                .and_then(|target| target.strip_prefix("android-").map(str::to_owned)),
            tag: config.get("tag.id").cloned(),
            abi: config.get("abi.type").cloned(),
            memory_mib: config
                .get("hw.ramSize")
                .and_then(|value| value.parse().ok()),
            cpus: config
                .get("hw.cpu.ncore")
                .and_then(|value| value.parse().ok()),
            width: config
                .get("hw.lcd.width")
                .and_then(|value| value.parse().ok()),
            height: config
                .get("hw.lcd.height")
                .and_then(|value| value.parse().ok()),
            density: config
                .get("hw.lcd.density")
                .and_then(|value| value.parse().ok()),
            disk_gib: config
                .get("disk.dataPartition.size")
                .and_then(|value| value.strip_suffix('G'))
                .and_then(|value| value.parse().ok()),
            orientation: config.get("hw.initialOrientation").cloned(),
            gpu: config
                .get("hw.gpu.mode")
                .and_then(|value| GpuMode::from_id(value)),
            auto_run_package: config
                .get("bd.autoRunPackage")
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        });
    }
    avds.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(avds)
}

pub(crate) fn parse_ini(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            line.split_once('=')
                .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}
