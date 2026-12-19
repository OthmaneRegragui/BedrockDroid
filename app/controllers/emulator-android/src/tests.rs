//! Unit and ignored end-to-end tests for the emulator backend.

use crate::avd::{align_panel_orientation_file, avd_config_text, parse_ini};
use crate::launch::{build_launch_args, find_free_port, validate_port};
use crate::*;
use bd_home::{AndroidEnvironment, Home};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn temp_tree(name: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "bd-emulator-android-{name}-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("temp tree");
    path
}

fn home_with_image(root: &Path, spec: &AvdSpec) -> Home {
    let home = Home::resolve(
        Some(&root.join("project")),
        root,
        &AndroidEnvironment::empty(),
    )
    .expect("home");
    home.ensure_layout().expect("layout");
    let image = home
        .sdk_dir()
        .join("system-images")
        .join(format!("android-{}", spec.api))
        .join(&spec.tag)
        .join(&spec.abi);
    std::fs::create_dir_all(&image).expect("image");
    for file in ["system.img", "ramdisk.img", "kernel-ranchu"] {
        std::fs::write(image.join(file), b"test").expect("image file");
    }
    std::fs::write(
        image.join("provision.json"),
        r#"{"backend":"android-emulator"}"#,
    )
    .expect("manifest");
    home
}

#[test]
fn sdk_platform_tools_link_is_contained_and_idempotent() {
    let tree = temp_tree("sdk-link");
    let home = Home::resolve(
        Some(&tree.join("project")),
        &tree,
        &AndroidEnvironment::empty(),
    )
    .expect("home");
    home.ensure_layout().expect("layout");
    let runtime_tools = home.runtime_dir().join("platform-tools");
    std::fs::create_dir_all(&runtime_tools).expect("platform-tools");
    std::fs::write(runtime_tools.join("adb"), b"test").expect("adb");
    ensure_sdk_platform_tools(&home).expect("first link");
    ensure_sdk_platform_tools(&home).expect("idempotent link");
    let linked = home.sdk_dir().join("platform-tools");
    assert!(linked.is_dir());
    assert_eq!(
        std::fs::read(linked.join("adb")).expect("linked adb"),
        b"test"
    );
}

#[test]
fn parses_emulator_version_output() {
    assert_eq!(
        parse_version_output("Android emulator version 37.2.13.0 (build_id 16740729)"),
        Some("37.2.13.0".to_owned())
    );
    assert_eq!(parse_version_output("QEMU emulator version 11.0.3"), None);
}

#[test]
fn environment_is_project_local() {
    let tree = temp_tree("env");
    let home = Home::resolve(
        Some(&tree.join("project")),
        &tree,
        &AndroidEnvironment::empty(),
    )
    .expect("home");
    let environment = EmulatorEnvironment::new(&home, true);
    let env: BTreeMap<_, _> = environment.env_pairs().into_iter().collect();
    assert_eq!(
        env.get("ANDROID_AVD_HOME").map(OsString::as_os_str),
        Some(home.avd_dir().as_os_str())
    );
    assert_eq!(
        env.get("ANDROID_SDK_ROOT").map(OsString::as_os_str),
        Some(home.sdk_dir().as_os_str())
    );
    assert_ne!(
        env.get("ANDROID_ADB_SERVER_PORT"),
        Some(&OsString::from("5037"))
    );
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn creates_and_lists_project_avds() {
    let tree = temp_tree("avd");
    let spec = AvdSpec {
        name: "test-avd".to_owned(),
        api: "29".to_owned(),
        tag: "google_apis_playstore".to_owned(),
        abi: "x86_64".to_owned(),
        ..AvdSpec::default()
    };
    let home = home_with_image(&tree, &spec);
    let avd = create_avd(&home, &spec, false).expect("create");
    assert!(avd.directory.is_dir());
    assert!(avd.ini.is_file());
    let config = std::fs::read_to_string(avd.directory.join("config.ini")).expect("config");
    assert!(
        config.contains("image.sysdir.1=system-images/android-29/google_apis_playstore/x86_64/")
    );
    assert!(config.contains("hw.gpu.mode=auto"));
    assert!(config.contains("PlayStore.enabled=true"));
    assert!(config.contains("hw.ramSize=2048"));
    assert!(config.contains("hw.initialOrientation=portrait"));
    assert!(config.contains("bd.autoRunPackage=\n"));
    assert!(!config.contains("bd.fullscreen="));
    let avds = list_avds(&home).expect("list");
    assert_eq!(avds.len(), 1);
    assert_eq!(avds[0].name, "test-avd");
    assert_eq!(avds[0].api.as_deref(), Some("29"));
    assert_eq!(avds[0].tag.as_deref(), Some("google_apis_playstore"));
    assert_eq!(avds[0].abi.as_deref(), Some("x86_64"));
    assert_eq!(avds[0].memory_mib, Some(2048));
    assert_eq!(avds[0].cpus, Some(2));
    assert_eq!(avds[0].width, Some(1080));
    assert_eq!(avds[0].height, Some(1920));
    assert_eq!(avds[0].density, Some(240));
    assert_eq!(avds[0].disk_gib, Some(6));
    assert_eq!(avds[0].orientation.as_deref(), Some("portrait"));
    assert_eq!(avds[0].gpu, Some(GpuMode::Auto));
    assert_eq!(avds[0].auto_run_package, None);
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn stores_per_avd_auto_run_package() {
    let tree = temp_tree("prefs");
    let spec = AvdSpec {
        name: "prefs-avd".to_owned(),
        auto_run_package: "com.mojang.minecraftpe".to_owned(),
        ..AvdSpec::default()
    };
    let home = home_with_image(&tree, &spec);
    create_avd(&home, &spec, false).expect("create");
    let config =
        std::fs::read_to_string(home.avd_dir().join("prefs-avd.avd/config.ini")).expect("config");
    assert!(config.contains("bd.autoRunPackage=com.mojang.minecraftpe\n"));
    let avds = list_avds(&home).expect("list");
    assert_eq!(
        avds[0].auto_run_package.as_deref(),
        Some("com.mojang.minecraftpe")
    );

    let cleared = AvdSpec {
        auto_run_package: String::new(),
        ..spec
    };
    update_avd(&home, "prefs-avd", &cleared).expect("update");
    let avds = list_avds(&home).expect("list");
    assert_eq!(avds[0].auto_run_package, None);
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn updates_only_launch_parameters() {
    let tree = temp_tree("update-prefs");
    let spec = AvdSpec {
        name: "update-prefs".to_owned(),
        memory_mib: 4096,
        ..AvdSpec::default()
    };
    let home = home_with_image(&tree, &spec);
    create_avd(&home, &spec, false).expect("create");

    set_avd_launch_params(&home, "update-prefs", Some("com.mojang.minecraftpe")).expect("update");
    let config = std::fs::read_to_string(home.avd_dir().join("update-prefs.avd/config.ini"))
        .expect("config");
    assert!(config.contains("bd.autoRunPackage=com.mojang.minecraftpe\n"));
    assert!(
        config.contains("hw.ramSize=4096\n"),
        "hardware config must be preserved"
    );

    // A partial update leaves the package untouched.
    set_avd_launch_params(&home, "update-prefs", None).expect("partial");
    let avds = list_avds(&home).expect("list");
    assert_eq!(
        avds[0].auto_run_package.as_deref(),
        Some("com.mojang.minecraftpe")
    );

    // Clearing the package removes it from the summary.
    set_avd_launch_params(&home, "update-prefs", Some("")).expect("clear");
    let avds = list_avds(&home).expect("list");
    assert_eq!(avds[0].auto_run_package, None);

    // An invalid package is rejected without touching the config.
    assert!(set_avd_launch_params(&home, "update-prefs", Some("not a package")).is_err());
    // An unknown AVD is reported.
    assert!(set_avd_launch_params(&home, "missing", Some("a.b")).is_err());
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn avds_enable_audio_output() {
    let spec = AvdSpec {
        name: "audio-avd".to_owned(),
        ..AvdSpec::default()
    };
    let config = avd_config_text(&spec);
    assert!(config.contains("hw.audioOutput=yes\n"));
    assert!(config.contains("hw.audioInput=no\n"));
}

fn launch_options(headless: bool) -> LaunchOptions {
    LaunchOptions {
        avd: "audio-avd".to_owned(),
        headless,
        gpu: GpuMode::Swangle,
        memory_mib: None,
        cpus: None,
        port: 5554,
        boot_timeout: Duration::from_secs(30),
        fullscreen: false,
        vsync_hz: None,
    }
}

#[test]
fn headless_launches_keep_the_audio_backend() {
    // The emulator's `-no-window` path selects a headless QEMU build that
    // cannot initialize PulseAudio here. Suppress the display at the QEMU
    // layer instead so the guest still reaches the host audio sink.
    let args = build_launch_args(&launch_options(true), 5554, GpuMode::Swangle);
    assert!(args.iter().any(|arg| arg == "-qemu"));
    assert!(args.iter().any(|arg| arg == "-display"));
    assert!(args.iter().any(|arg| arg == "none"));
    assert!(!args.iter().any(|arg| arg == "-no-window"));
    assert!(!args.iter().any(|arg| arg == "-no-audio"));
}

#[test]
fn windowed_launches_do_not_forward_display_args() {
    let args = build_launch_args(&launch_options(false), 5554, GpuMode::Swangle);
    assert!(!args.iter().any(|arg| arg == "-qemu"));
    assert!(!args.iter().any(|arg| arg == "-display"));
    assert!(!args.iter().any(|arg| arg == "-no-window"));
    assert!(!args.iter().any(|arg| arg == "-no-audio"));
}

#[test]
fn compact_profile_reaches_the_emulator_argv() {
    let mut options = launch_options(true);
    options.memory_mib = Some(1536);
    options.cpus = Some(2);
    let args = build_launch_args(&options, 5554, GpuMode::Host);
    let memory = args
        .iter()
        .position(|arg| arg == "-memory")
        .expect("-memory flag");
    assert_eq!(args.get(memory + 1).map(String::as_str), Some("1536"));
    let cores = args
        .iter()
        .position(|arg| arg == "-cores")
        .expect("-cores flag");
    assert_eq!(args.get(cores + 1).map(String::as_str), Some("2"));
    // -qemu must stay last: everything after it is forwarded to QEMU.
    assert_eq!(
        args.iter().rposition(|arg| arg == "-qemu"),
        Some(args.len() - 3)
    );
}

#[test]
fn guest_vsync_follows_fast_host_monitors() {
    // 60 Hz and unknown readings keep the emulator default.
    assert_eq!(guest_vsync_hz(59.94), None);
    assert_eq!(guest_vsync_hz(60.0), None);
    assert_eq!(guest_vsync_hz(89.9), None);
    assert_eq!(guest_vsync_hz(0.0), None);
    assert_eq!(guest_vsync_hz(f32::NAN), None);
    assert_eq!(guest_vsync_hz(f32::INFINITY), None);
    // Higher-refresh monitors raise the guest rate, capped at 120 Hz.
    assert_eq!(guest_vsync_hz(90.0), Some(90));
    assert_eq!(guest_vsync_hz(119.88), Some(119));
    assert_eq!(guest_vsync_hz(120.0), Some(120));
    assert_eq!(guest_vsync_hz(143.97), Some(120));
    assert_eq!(guest_vsync_hz(240.0), Some(120));
}

#[test]
fn play_vsync_override_reaches_the_emulator_argv() {
    let mut options = launch_options(true);
    options.vsync_hz = Some(120);
    let args = build_launch_args(&options, 5554, GpuMode::Host);
    let index = args
        .iter()
        .position(|arg| arg == "-vsync-rate")
        .expect("-vsync-rate flag");
    assert_eq!(args.get(index + 1).map(String::as_str), Some("120"));
    // -qemu must stay last: everything after it is forwarded to QEMU.
    assert_eq!(
        args.iter().rposition(|arg| arg == "-qemu"),
        Some(args.len() - 3)
    );
}

#[test]
fn launches_without_a_vsync_override_keep_the_default() {
    let args = build_launch_args(&launch_options(true), 5554, GpuMode::Host);
    assert!(!args.iter().any(|arg| arg == "-vsync-rate"));
}

#[test]
fn landscape_avds_write_a_wide_panel() {
    let spec = AvdSpec {
        name: "landscape-avd".to_owned(),
        width: 1080,
        height: 1920,
        orientation: "landscape".to_owned(),
        ..AvdSpec::default()
    };
    let config = avd_config_text(&spec);
    assert!(config.contains("hw.lcd.width=1920\n"));
    assert!(config.contains("hw.lcd.height=1080\n"));
    assert!(config.contains("hw.initialOrientation=landscape\n"));
}

#[test]
fn portrait_avds_write_a_tall_panel() {
    let spec = AvdSpec {
        name: "portrait-avd".to_owned(),
        width: 1920,
        height: 1080,
        orientation: "portrait".to_owned(),
        ..AvdSpec::default()
    };
    let config = avd_config_text(&spec);
    assert!(config.contains("hw.lcd.width=1080\n"));
    assert!(config.contains("hw.lcd.height=1920\n"));
    assert!(config.contains("hw.initialOrientation=portrait\n"));
}

#[test]
fn aligns_legacy_landscape_panel_on_launch() {
    let tree = temp_tree("align-panel");
    let config_path = tree.join("config.ini");
    std::fs::write(
        &config_path,
        "hw.lcd.width=1080\nhw.lcd.height=1920\nhw.initialOrientation=landscape\nhw.ramSize=2048\n",
    )
    .expect("write config");
    align_panel_orientation_file(&config_path).expect("align");
    let config = std::fs::read_to_string(&config_path).expect("config");
    assert!(config.contains("hw.lcd.width=1920\n"));
    assert!(config.contains("hw.lcd.height=1080\n"));
    assert!(config.contains("hw.ramSize=2048\n"));
    align_panel_orientation_file(&config_path).expect("idempotent align");
    let again = std::fs::read_to_string(&config_path).expect("config");
    assert_eq!(config, again);
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn updates_and_deletes_project_avds() {
    let tree = temp_tree("update");
    let spec = AvdSpec {
        name: "test-avd".to_owned(),
        ..AvdSpec::default()
    };
    let home = home_with_image(&tree, &spec);
    create_avd(&home, &spec, false).expect("create");
    let updated = AvdSpec {
        memory_mib: 4096,
        cpus: 4,
        width: 720,
        height: 1280,
        density: 320,
        disk_gib: 8,
        orientation: "landscape".to_owned(),
        ..spec.clone()
    };
    update_avd(&home, "test-avd", &updated).expect("update");
    let avds = list_avds(&home).expect("list");
    assert_eq!(avds[0].memory_mib, Some(4096));
    assert_eq!(avds[0].cpus, Some(4));
    assert_eq!(avds[0].width, Some(1280));
    assert_eq!(avds[0].height, Some(720));
    assert_eq!(avds[0].density, Some(320));
    assert_eq!(avds[0].disk_gib, Some(8));
    assert_eq!(avds[0].orientation.as_deref(), Some("landscape"));

    let renamed = AvdSpec {
        name: "other-avd".to_owned(),
        ..updated
    };
    assert!(update_avd(&home, "test-avd", &renamed).is_err());

    delete_avd(&home, "test-avd").expect("delete");
    assert!(list_avds(&home).expect("list").is_empty());
    assert!(delete_avd(&home, "test-avd").is_err());
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn refuses_to_replace_an_avd_without_force() {
    let tree = temp_tree("force");
    let spec = AvdSpec::default();
    let home = home_with_image(&tree, &spec);
    create_avd(&home, &spec, false).expect("create");
    let error = create_avd(&home, &spec, false).expect_err("must refuse");
    assert!(matches!(error, EmulatorError::AvdExists { .. }));
    create_avd(&home, &spec, true).expect("force");
    let _ = std::fs::remove_dir_all(tree);
}

#[test]
fn rejects_unsafe_avd_fields() {
    let spec = AvdSpec {
        api: "../21".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        tag: "google_apis/../../escape".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        abi: "x86_64/../../escape".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        name: "../escape".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        orientation: "sideways".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        auto_run_package: "com.example;rm -rf /".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_err());
    let spec = AvdSpec {
        auto_run_package: "  ".to_owned(),
        ..AvdSpec::default()
    };
    assert!(spec.validate().is_ok());
}

#[test]
fn parses_avd_ini_values() {
    let values = parse_ini("path=/x/y.avd\ntarget=android-21\n# comment\nhw.ramSize=2048\n");
    assert_eq!(values.get("path").map(String::as_str), Some("/x/y.avd"));
    assert_eq!(values.get("target").map(String::as_str), Some("android-21"));
    assert_eq!(values.get("hw.ramSize").map(String::as_str), Some("2048"));
}

#[test]
fn maps_renderer_ids_and_legacy_aliases() {
    assert_eq!(GpuMode::from_id("auto"), Some(GpuMode::Auto));
    assert_eq!(GpuMode::from_id("host"), Some(GpuMode::Host));
    assert_eq!(GpuMode::from_id("swangle"), Some(GpuMode::Swangle));
    assert_eq!(
        GpuMode::from_id("swiftshader_indirect"),
        Some(GpuMode::SwiftShader)
    );
    assert_eq!(GpuMode::from_id("lavapipe"), Some(GpuMode::Lavapipe));
    assert_eq!(GpuMode::from_id("software"), Some(GpuMode::Software));
    assert_eq!(GpuMode::from_id("off"), None);
}

#[test]
fn only_even_ports_in_the_emulator_range_are_accepted() {
    assert_eq!(validate_port(5560).expect("valid"), 5560);
    assert!(validate_port(5561).is_err());
    assert!(validate_port(5000).is_err());
    assert!(validate_port(5037).is_err());
    let port = find_free_port().expect("free port");
    assert!(port.is_multiple_of(2));
    assert!((MIN_PORT..=MAX_PORT).contains(&port));
}

/// Full gaming-mode round trip on a live emulator. Set `BD_GAMING_PID` and
/// `BD_GAMING_SERIAL` (and optionally `BD_GAMING_HOME`) before running with
/// `--ignored`; the emulator window must be on the active X display.
#[test]
#[ignore = "requires a running emulator: BD_GAMING_PID, BD_GAMING_SERIAL, DISPLAY"]
fn gaming_mode_hotkeys_and_bars_e2e() {
    let pid: u32 = std::env::var("BD_GAMING_PID")
        .expect("BD_GAMING_PID")
        .parse()
        .expect("numeric pid");
    let serial = std::env::var("BD_GAMING_SERIAL").expect("BD_GAMING_SERIAL");
    let home_arg = std::env::var("BD_GAMING_HOME").ok();
    let home = Home::from_env(home_arg.as_deref().map(Path::new)).expect("home");

    let (tx, rx) = mpsc::channel();
    let watcher = HotkeyWatcher::start(pid, move |key| {
        let _ = tx.send(key);
    })
    .expect("hotkey watcher");
    #[cfg(target_os = "linux")]
    crate::x11::focus_test_window(pid).expect("focus emulator window");

    // F11 enters gaming mode.
    #[cfg(target_os = "linux")]
    crate::x11::press_test_key(0xffbf).expect("F11");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3)).expect("F11 event"),
        GamingHotkey::Toggle
    );

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let on = runtime
        .block_on(set_gaming_mode(&home, pid, &serial, true))
        .expect("enter gaming mode");
    assert!(on.pointer_captured);
    assert!(on.guest_applied, "warnings: {:?}", on.warnings);

    let adb = isolated_adb(&home).expect("adb");
    let policy = runtime
        .block_on(adb.shell(&serial, &["settings", "get", "global", "policy_control"]))
        .expect("read policy_control");
    assert!(policy.contains("immersive"), "policy: {policy}");

    // Escape leaves gaming mode (grabbed only while it is active).
    watcher.set_escape_enabled(true);
    #[cfg(target_os = "linux")]
    crate::x11::press_test_key(0xff1b).expect("Escape");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3))
            .expect("Escape event"),
        GamingHotkey::Exit
    );

    runtime
        .block_on(set_gaming_mode(&home, pid, &serial, false))
        .expect("leave gaming mode");
    let policy = runtime
        .block_on(adb.shell(&serial, &["settings", "get", "global", "policy_control"]))
        .expect("read policy_control");
    assert!(!policy.contains("immersive"), "policy: {policy}");
}

#[test]
fn play_cleanup_lists_are_consistent() {
    for package in PLAY_KEEP_PACKAGES
        .iter()
        .chain(PLAY_UNINSTALL_PACKAGES)
        .chain(PLAY_FREEZE_PACKAGES)
        .chain(PLAY_STOP_LAUNCHERS)
    {
        assert!(!package.is_empty(), "empty package name");
        assert!(
            !package.chars().any(char::is_whitespace),
            "invalid package name: {package:?}"
        );
    }

    // The game, Play services, the store, and the launcher are never removed or
    // disabled: one list owns each package.
    for package in PLAY_KEEP_PACKAGES.iter().chain(PLAY_STOP_LAUNCHERS) {
        assert!(
            !PLAY_UNINSTALL_PACKAGES.contains(package),
            "{package} is both kept and uninstalled"
        );
        assert!(
            !PLAY_FREEZE_PACKAGES.contains(package),
            "{package} is both kept and frozen"
        );
    }

    let mut all: Vec<&str> = PLAY_UNINSTALL_PACKAGES
        .iter()
        .chain(PLAY_FREEZE_PACKAGES)
        .copied()
        .collect();
    all.extend_from_slice(PLAY_KEEP_PACKAGES);
    all.extend_from_slice(PLAY_STOP_LAUNCHERS);
    let mut unique = all.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        all.len(),
        unique.len(),
        "duplicate entry in the package lists"
    );

    // The user asked for these specific apps to be uninstalled, not disabled.
    for package in [
        "com.google.android.calendar",
        "com.android.camera2",
        "com.google.android.projection.gearhead",
        "com.google.android.gm",
        "com.google.android.apps.maps",
        "com.google.android.tts",
        "com.google.android.googlequicksearchbox",
    ] {
        assert!(
            PLAY_UNINSTALL_PACKAGES.contains(&package),
            "{package} should be uninstalled"
        );
    }

    // The home screen must remain installed and enabled for windowed launches.
    assert!(PLAY_KEEP_PACKAGES.contains(&"com.mojang.minecraftpe"));
    // Store and Microsoft sign-in dependencies must not be frozen.
    for package in [
        "com.google.android.webview",
        "com.android.webview",
        "com.google.android.packageinstaller",
        "com.android.packageinstaller",
        "com.google.android.permissioncontroller",
        "com.android.permissioncontroller",
    ] {
        assert!(
            PLAY_KEEP_PACKAGES.contains(&package),
            "{package} should stay enabled"
        );
        assert!(
            !PLAY_FREEZE_PACKAGES.contains(&package),
            "{package} must not be frozen"
        );
    }
    for package in PLAY_STOP_LAUNCHERS {
        assert!(
            !PLAY_UNINSTALL_PACKAGES.contains(package),
            "{package} must not be uninstalled"
        );
        assert!(
            !PLAY_FREEZE_PACKAGES.contains(package),
            "{package} must not be disabled"
        );
    }
}
