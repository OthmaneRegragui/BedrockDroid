# Architecture

## Purpose and current scope

BedrockDroid is planned as a Rust-first Android gaming environment manager. It
will provision a virtual device, manage its lifecycle, connect over ADB, and
provide PC input mapping for Android games that the user installs through a
legitimate route.

This revision is a feasibility proof of concept with a verified Android path. It
implements:

- host and virtualization detection;
- a project-local home with Android-path isolation and contained ADB state;
- contained QEMU runtime provisioning and capability reporting (diagnostics);
- QEMU process lifecycle through QMP;
- official Android Emulator provisioning, project-local AVDs, launch, boot wait,
  and shutdown;
- official platform-tools provisioning and serial-targeted ADB queries;
- project-local disk image creation and import;
- official Google APIs/Google Play cataloging and license-gated installation;
- verified, resumable downloads with manifests;
- a diagnostics CLI, structured logs, and a whiptail/dialog shell UI;
- a verified Android 10 (API 29) Google Play guest with selectable `-gpu`
  renderers (`host`, windowed `auto`, `lavapipe`, and headless `swangle`
  verified), orientation locking, per-installation auto-run, immersive
  system-bar hiding, and pinned lock-task kiosk mode.

It does not implement the Tauri UI, display embedding, custom input remapping,
storage, Google Play sign-in/certification, or Minecraft execution. Those layers
must not be presented as working.

## Repository layout (MVC-style)

The workspace groups every crate by its role instead of keeping a flat `crates/`
directory:

```text
app/
|-- models/          domain state, validation, and external gateways
|   |-- bd-home/           project-local layout and isolation rules
|   |-- platform/          host and virtualization probing
|   |-- emulator-api/      emulator specifications and shared types
|   |-- emulator-qemu/     QEMU discovery, arguments, QMP, lifecycle
|   `-- android-adb/       ADB discovery, parsing, and boot readiness
|-- controllers/     use cases and orchestration
|   |-- app-core/          doctor report and component composition
|   |-- emulator-android/  AVD specification and Android Emulator lifecycle
|   `-- provision/         verified downloads and component installation
`-- views/           presentation only
    |-- bdgui/             native egui launcher
    `-- bdctl/             command-line interface
```

- **Model** changes own data, validation, and external-system adapters. Add or
  change AVD fields, project paths, manifests, and command wrappers here.
- **Controller** changes own workflows that combine models: diagnostics,
  provisioning, license gates, launch/stop, and install/delete sequences.
- **View** changes own rendering and input only. The native launcher is
  `app/views/bdgui`; the CLI is `app/views/bdctl`.

The crate names and binaries are unchanged (`bdctl`, `bdgui`), so build and run
commands keep working. Keep new cross-layer calls flowing downhill:
`views -> controllers -> models`. Views must not reach around a controller for a
multi-step workflow.

Inside the GUI view crate, `app/views/bdgui/src` separates application code by
responsibility:

```text
src/
|-- main.rs         startup, argument parsing, window creation
|-- model.rs        launcher state, AVD/image data, events, background jobs
|-- controller.rs   workflows, background jobs, license gates, state transitions
`-- view.rs         egui pages, dialogs, palette, pixel widgets, theme
```

Add AVD or image fields to `model.rs`, workflow changes to `controller.rs`, and
rendering or layout changes to `view.rs`. `main.rs` should remain startup only.

The CLI view is likewise split by feature instead of one file:

```text
app/views/bdctl/src/
|-- main.rs          startup, tracing, home resolution
|-- cli.rs           clap schema and argument conversions
`-- commands/
    |-- adb.rs       ADB probe/info/wait
    |-- android.rs   Google system-image catalog/install
    |-- diagnostics.rs
    |-- emulator.rs  emulator, AVD, launch
    |-- format.rs    shared output formatting
    |-- image.rs     project disk images
    |-- runtime.rs   runtime provisioning/import/status
    `-- vm.rs        QEMU smoke test
```

Both binaries stay thin at the view layer: they call controller crates for
workflows and never reach into model internals directly.

## Current component map

```text
bdctl (CLI)
  |
  +-- bd-home::Home
  |     +-- default/adopted project root
  |     +-- Android-path guards and containment
  |     +-- private ADB port derivation
  |
  +-- app-core::doctor()
  |     +-- platform::probe_host()
  |     +-- emulator-qemu::discover()
  |     +-- android-adb::Adb::{version, devices}
  |
  +-- provision
  |     +-- Downloader (HTTPS, size/SHA-1, resume, retry)
  |     +-- alpine QEMU provisioning / manual import
  |     +-- stable Android Emulator plan/download/extract/manifest
  |     +-- platform-tools provisioning / manual import
  |     +-- blank image create/import
  |     +-- Google system-image catalog and license-gated install
  |
  +-- emulator-qemu::QemuVm
  |     +-- QemuInstallation
  |     +-- build_qemu_args()
  |     +-- QmpClient (Unix socket; loopback TCP on Windows)
  |     +-- tokio::process::Child
  |
  +-- emulator-android
  |     +-- discovery and version probe
  |     +-- isolated environment (HOME, SDK/AVD homes, TMPDIR, ADB port)
  |     +-- AvdSpec validation and config.ini generation
  |     +-- child process launch and boot wait
  |     +-- Ctrl-C/window-close shutdown through ADB
  |
  +-- android-adb::Adb
        +-- private server environment
        +-- adb version / devices -l
        +-- adb -s <serial> shell getprop
        +-- wait_for_boot()
        +-- kill_emulator()

run-ui.sh (whiptail/dialog)
  +-- license display and acceptance gates
  +-- configuration and .bedrockdroid/run-ui.conf
  +-- component checks, AVD creation, launch, status

platform          HostInfo, CpuArch, VirtualizationProbe
bd-home           project layout, containment, isolation, ADB port
provision         verified downloads and component installation
emulator-api      VmSpec, Accel, DiskFormat, DisplayMode, VmState
emulator-qemu     QEMU discovery, args, QMP, lifecycle
emulator-android  Android Emulator discovery, AVDs, launch, boot, shutdown
android-adb       ADB discovery, parsing, boot readiness
app-core          DoctorReport and component composition
```

## Planned component map

```text
Tauri UI (thin)
      |
      v
app-core (state, commands, events, single source of truth)
      |
      +-----------+-----------+-------------+-------------+
      |           |           |             |             |
provisioning  emulator-*   android-adb   input-engine  storage-manager
      |           |           |             |             |
manifest +    Android       ADB          SDL3 / OS     user-authorized
verified      Emulator +    per-device   input capture  file access
downloads     QEMU diag.    serial
      |
      v
Android virtual device
      |
Google Play / Minecraft only through official, approved interfaces
```

The Android Emulator is the chosen backend. The `EmulatorBackend` trait is
still deferred until AVD delete/repair, snapshots, and a persistent device
registry are designed; the current `emulator-android` crate exposes concrete
functions instead.

## Data flow: doctor

1. `platform` reads OS, architecture, and host virtualization evidence. On Linux
   it checks `/proc/cpuinfo` for `vmx`/`svm`, `/dev/kvm` type, and open access.
2. `emulator-qemu` prefers the project-contained runtime manifest, then any
   explicitly configured fallback, runs `--version`, `-accel help`, and
   `-display help`, and parses the results.
3. `android-adb` locates `adb` and runs `adb version` and `adb devices -l`.
4. `app-core` composes a `DoctorReport`, adds warnings, and sets a conservative
   readiness value. Readiness means "host prerequisites for a VM spike", never
   Android or Minecraft support.
5. The CLI prints human-readable output or serialized JSON. Logs remain on
   stderr so JSON output is machine-readable.

## Data flow: contained runtime provisioning

1. `bd-home` resolves the project root, creates the private layout, and refuses
   a home inside a known Android tree.
2. QEMU provisioning downloads Alpine's APKINDEX and referenced signing keys,
   extracts `apk.static`, and asks `apk` to install `qemu-system-x86_64` into
   `runtime/qemu-root` with signature verification.
3. The finished runtime is invoked through the bundled musl loader with an
   explicit library path and probed for version and capabilities. A manifest at
   `runtime/qemu.json` records the invocation, source, and install time.
4. A failed provision removes the partial runtime and manifest. `--force`
   replaces an existing runtime through guarded tree removal.
5. Platform-tools provisioning reads Google's repository XML, downloads the
   official Linux archive, verifies size and SHA-1, extracts `adb`, runs
   `adb version`, and writes `runtime/platform-tools/provision.json`.
6. `runtime import` is the manual path for other hosts; imported components are
   copied into the project runtime and probed the same way.

## Data flow: official Android image catalog and install

1. `android catalog` downloads Google's official Google APIs or Google Play
   system-image XML, filters it by tag and ABI, and returns API, revision, size,
   SHA-1, license ID, and `backend: android-emulator`.
2. `android install` prints the official license and refuses to download unless
   `--accept-license` is present.
3. The archive is downloaded into `downloads/` with `.part` resume support and
   retries, then verified against the published size and SHA-1.
4. The archive is extracted into a staging directory. A single shared top-level
   directory is stripped, preventing duplicate-ABI layouts, and the result is
   renamed into `sdk/system-images/android-<api>/<tag>/<abi>/`.
5. `provision.json` records provenance and the emulator-only backend. This is
   installation evidence, not boot evidence by itself.

The verified installation is Android 10 (API 29),
`google_apis_playstore`, x86_64, revision 9.0.0, SHA-1
`96569c901288b5c29f3699c481ac491eadf368d1`, under
`.bedrockdroid/sdk/system-images/android-29/google_apis_playstore/x86_64`.

## Data flow: Android Emulator provisioning and AVD lifecycle

1. `emulator plan` reads Google's official stable-channel repository XML and
   selects the Linux x86_64 package for revision 37.2.13 (build 16740729).
2. `emulator install` prints the official SDK license and refuses to download
   without `--accept-license`. The archive is downloaded, size/SHA-1 verified,
   extracted under `sdk/emulator`, and recorded in `provision.json`. No system
   emulator or SDK installation is used.
3. `emulator avd create` validates the AVD name, API, tag, ABI, memory, vCPU,
   display, disk, and auto-run package values, requires an installed image, and
   writes a project-local `.ini`/`.avd/config.ini` with the selected
   `hw.gpu.mode`, Play enabled, the selected data partition size,
   `hw.initialOrientation`, and the per-AVD `bd.autoRunPackage` launch
   parameter. Display dimensions are normalized to the selected orientation:
   landscape AVDs store a
   wide panel (for example `1920x1080`) because the emulator derives the
   effective initial orientation from the panel's wide axis.
4. `emulator run` constructs a fully isolated child environment: private
   `HOME`, `ANDROID_USER_HOME`, `ANDROID_AVD_HOME`, `ANDROID_EMULATOR_HOME`,
   `ANDROID_SDK_ROOT`, `TMPDIR`, `ANDROID_TMP`, `TEST_TMPDIR`, and the
   home-derived ADB port. It launches the emulator with an argv vector and
   per-run stdout/stderr logs. Cameras are disabled and `-no-metrics` is passed.
5. Boot is confirmed through serial-targeted ADB until
   `sys.boot_completed=1`; the CLI reports release, SDK, ABI, and model. After
   boot it extends the screen timeout, disables animation scales, locks the
   requested orientation (derived from the natural panel axes reported by
   `wm size`), starts the per-AVD auto-run package, and applies a
   package-scoped immersive bar override for that package.
6. The process stays attached until the window closes or Ctrl-C. Shutdown is
   requested with `adb emu kill`, then escalates to killing the child if it does
   not exit within a bounded wait. Logs remain under `runs/`.

Headless sessions request `swangle` when `auto` was selected: the emulator's
headless `auto` path crashed with `SIGSEGV` on emulator 37.2.13, while `swangle`
booted reliably. Windowed `auto`, `host`, and `lavapipe` launches have also been
verified. The launch arguments are `-avd bd-api29 -no-snapshot -no-boot-anim
-netfast -accel on -gpu swangle -no-metrics -camera-back none -camera-front none`;
`-netfast` keeps the guest network unthrottled. Headless launches append
`-qemu -display none` instead of `-no-window`: the emulator's dedicated headless
QEMU build cannot initialize PulseAudio on this host, which silently leaves the
guest muted. The regular QEMU binary with QEMU-level display suppression keeps
guest audio connected to the host sink. Boot completed in roughly 16-30 seconds
on the development host.

## Data flow: shell UI

1. `run-ui.sh` builds a release `bdctl` if it is missing or stale, then renders a
   whiptail or dialog menu.
2. License menu entries print the official text without installing. Run paths
   install ADB, the emulator, and the selected system image only after the user
   views and accepts each license.
3. Configuration writes `.bedrockdroid/run-ui.conf` with mode-restricted
   permissions and passes the values to `bdctl emulator avd create`. The shell
   UI fixes the auto-run package to `com.mojang.minecraftpe` and applies it
   through `bdctl emulator avd update` so it also takes effect when an existing
   AVD is kept rather than recreated.
4. The saved quick-run path reuses the configured AVD. The full path can
   recreate the project-local AVD after explicit confirmation.
5. Temporary UI files live under `.bedrockdroid/tmp/run-ui.*` and are removed on
   exit. The UI never writes to `/tmp` or to host Android directories.

## Data flow: native launcher

1. `bdgui` creates a current-thread Tokio runtime and runs the entire emulator
   lifecycle inside `block_on`: process spawn, boot wait, and exit wait. Tokio's
   Unix process reactor must be entered before `Command::spawn`; spawning from a
   plain thread panics in the pidfd reaper.
2. The launch job emits `Started` with the serial before waiting for boot, so the
   dashboard can show the serial and enable STOP immediately. `Booted` clears the
   busy state, and `Stopped` resets the run phase.
3. STOP is a separate job rather than a normal queued job. It must run while the
   launch job is still blocked waiting for the emulator process to exit, so it
   bypasses the single-job guard and is enabled from `Starting` through `Running`.
4. Background jobs are wrapped in `catch_unwind`; an unexpected panic is reported
   as `Failed`, which clears the busy state instead of leaving the dashboard stuck.
5. Settings persists the global renderer, fullscreen flag, automatic input
   flag, scrcpy quality preset, and guest memory profile in
   `<home>/launcher-settings.json`. Changing a setting writes immediately or
   on **Save settings**. The launch job reads the file before spawn, so the
   Play/STOP path always uses the last saved values. Play always starts `com.mojang.minecraftpe`; the arrow menu beside
   Play passes no package so Android boots to its home screen. The per-AVD
   `bd.autoRunPackage` value remains available to `bdctl`.
6. After boot the launch job applies the interactive performance profile
   (`screen_off_timeout`, `svc power stayon`, animation scales, Wi-Fi scan
   suppression), locks the requested orientation, and
   starts the selected package with `am start -W -n <package>/<activity>`.
   When an auto-run package launches, it also pins the package's task with
   `am task lock <id>`. Pinned lock-task mode applies the system's
   `STATUS_BAR_MASK_PINNED` flags for the session, which blank the status bar,
   hide notifications and heads-up alerts, and block shade expansion; Home,
   Recents, and Back are disabled as well.
   Failures in these post-boot steps are logged as activity lines and do not
   abort the emulator session. Fullscreen integrated launches resolve the
   monitor and rewrite the AVD panel before boot so the guest fills the
   display, capped by the scrcpy quality preset.
7. Gaming mode combines two independent host/guest steps: pointer capture on
   the emulator's X11 window and the guest immersive bar override. The Play
   panel and the F11/Escape hotkeys drive it; failures are reported per
   component instead of aborting the transition. Gaming mode applies the
   wildcard guest bar override. Play with an auto-run package applies a
   package-scoped override instead, so Minecraft runs without the status and
   navigation bars while the Android home screen and other apps keep them.
8. Each AVD also stores its renderer in `hw.gpu.mode`; the launcher-level
   renderer overrides it for Play/STOP launches. Before spawn, AVDs written by
   older builds are migrated when `hw.lcd.width`/`height` disagree with
   `hw.initialOrientation`, because the emulator otherwise ignores the
   requested landscape orientation and reverts ADB rotation shortly after boot.

## Data flow: ADB isolation

1. `android-adb` resolves the project-local `adb` and constructs an environment
   with private `HOME`, `ANDROID_USER_HOME`, and `TMPDIR`.
2. `ANDROID_ADB_SERVER_PORT` is the home-derived private port unless explicitly
   overridden with a valid unprivileged, non-5037 value.
3. Device commands require an explicit serial and run as argv arrays with
   timeouts; boot readiness is checked before property reads.
4. File transfers use the same isolated ADB. `android-adb::pull`/`push` accept
   only absolute paths under `/sdcard` or `/storage/emulated/0`, reject `..`
   traversal, and pass both paths as separate argv values with a ten-minute
   timeout. `emulator-android::guest_files` exposes two curated folders
   (`/sdcard/Download` and Minecraft's external data), stages them under
   `<home>/shared/downloads` and `<home>/shared/minecraft`, probes several
   known Minecraft locations across Android versions, and reports file counts
   and byte totals. This is a copy/sync rather than a live mount; the official
   image has no host folder mount. `bdctl emulator files` and the Play page's
   **PC file access** panel drive the same controller path.
5. The Android Emulator receives the same private ADB port plus `ANDROID_TMP`
   and `TEST_TMPDIR` under the project home, so emulator crash/temp files do not
   land in the host's shared `/tmp`.

## Data flow: QEMU smoke lifecycle

1. The CLI resolves `auto` acceleration from the host probe. If hardware
   acceleration is unavailable, it refuses rather than silently falling back to
   TCG. TCG requires the explicit `--accel tcg` diagnostic choice.
2. `VmSpec::validate` checks name characters, memory, vCPU count, disk
   existence, and that acceleration was resolved.
3. A per-run directory is created under the project home's `runs/` directory
   (optionally named with `--run-dir`). On Unix the directory is mode `0700`;
   log files are `0600`.
4. QEMU arguments are constructed as an argv vector. No shell is invoked.
5. The disk is exposed with `-blockdev` JSON:
   - a `file` node containing the exact path,
   - a `raw` or `qcow2` format node,
   - one `virtio-blk-pci` device.
6. QMP is exposed on a Unix socket with mode inherited from the run directory
   (`0700`), or on loopback TCP on Windows because Windows has no Unix-domain
   socket path for this use.
7. QEMU's stdout/stderr are redirected to per-run log files. The child has
   `kill_on_drop(true)`.
8. `QmpClient` reads the greeting, negotiates `qmp_capabilities`, sends
   `query-status`, and validates the expected state.
9. `stop()` sends `quit`, waits up to 10 seconds, then kills QEMU if necessary.
   The run summary records whether shutdown was graceful.
10. The QMP socket is removed. Logs remain for diagnostics.

## Security invariants in the implemented code

- **No shell interpolation.** QEMU, the Android Emulator, and ADB use `Command`
  with argument arrays.
- **Project containment.** All mutable state is under the project home, with
  `0700` directories and symlink-escape checks. Known Android SDK/AVD/Studio
  paths are never selected as a runtime, image, AVD, or import source, and are
  never modified; only their existence is reported.
- **Private ADB.** The project-local ADB server uses private homes and a
  home-derived port; it never attaches to the shared 5037 server.
- **Explicit device targeting.** ADB operations that target a device require a
  serial and pass it after `-s`.
- **Isolated emulator environment.** The official emulator receives private
  `HOME`, SDK/AVD/emulator homes, temp directories, and ADB port. It never reads
  or mutates host AVDs and does not use a system emulator or SDK.
- **Private run state.** Unix run directories are `0700` and logs are `0600`.
  QMP is local-only.
- **No credentials.** This increment has no Google account, Play, or token code.
- **Verified downloads.** Components come from official repositories; Google
  artifacts (platform-tools, emulator, system images) are size/SHA-1 verified,
  Alpine packages are `apk`-verified, and Android SDK components require
  explicit license acceptance before download.
- **Bounded waits.** QMP, ADB, boot, and shutdown operations have timeouts; hung
  processes are killed rather than left indefinitely.
- **No elevated privileges.** QEMU and the Android Emulator run as the invoking
  user.

See [security.md](security.md) for threats and remaining gaps.

## Error model

- `emulator-api::SpecError` covers invalid user configuration before QEMU runs.
- `emulator-qemu::QemuError` covers discovery, unsupported capabilities, early
  process exit, QMP failure, I/O, and invalid paths.
- `android-adb::AdbError` covers missing tools, command failures, timeouts,
  device readiness, and boot timeouts.
- The CLI uses `anyhow` only at the boundary to add user-facing context.

Errors include log paths and concrete remediation where possible. They do not
include credentials.

## Android-specific architecture risks

### Stock QEMU versus Android Emulator images

Official Android system images contain `kernel-ranchu` or `kernel-qemu`,
`ramdisk.img`, `system.img`, and `userdata.img`. They target the Android
Emulator's ranchu/goldfish virtual hardware. The Android Emulator is a QEMU
derivative with its own devices, ACPI data, and graphics transport; a stock QEMU
command line is not interchangeable with it.

Stock QEMU has never booted an official Google image in this project. The
project therefore chose the second option: a dedicated `emulator-android`
backend that drives the official Android Emulator and its AVD lifecycle. The
`emulator-qemu` runtime is retained for diagnostics and QMP smoke tests only.
See [decisions/0004-android-emulator-backend.md](decisions/0004-android-emulator-backend.md).

### Graphics and input

The Android Emulator renders the guest in its own XWayland window. The launcher
exposes the emulator's real `-gpu` modes:

| Option | Emulator value | Path |
| --- | --- | --- |
| Auto (recommended) | `auto` | Emulator-selected; windowed sessions normally use the host GPU |
| Host GPU (OpenGL / Vulkan) | `host` | Host OpenGL and hardware Vulkan |
| ANGLE + SwiftShader | `swangle` | ANGLE GLES over SwiftShader, SwiftShader Vulkan |
| SwiftShader | `swiftshader` | Google software GLES/Vulkan |
| Lavapipe (Vulkan) | `lavapipe` | Mesa software Vulkan |
| Software | `software` | Emulator default software renderer |

Vulkan is available through the `host`, `lavapipe`, and `swangle` paths; there is
no separate `vulkan` flag in emulator 37.2.13. Verified on this host: `host`
booted headless, `auto` booted windowed, `lavapipe` booted windowed, and
`swangle` booted headless. `auto` crashed with `SIGSEGV` in headless mode, so
headless `auto` is mapped to `swangle` before the argv is built. `swangle`,
`swiftshader`, `lavapipe`, and `software` are software-backed and are not
hardware-acceleration or gaming-performance claims.

Panel orientation is part of the AVD configuration, not just a post-boot ADB
setting. The emulator derives the effective `hw.initialOrientation` from the
wide axis of `hw.lcd.width`/`height`; a 1080x1920 panel is always treated as
portrait even when `hw.initialOrientation=landscape`, and it undoes guest
rotation a few seconds after boot. AVD creation and update therefore write the
panel in the selected orientation, and launches migrate legacy mismatched
configs. Post-boot orientation then selects rotation `0` or `1` relative to the
natural panel reported by `wm size`.

Auto-run is stored per installation in `bd.autoRunPackage` inside the AVD's
`config.ini`. `bdctl emulator avd create/update` writes it, and `bdctl emulator
run` and `bdctl emulator play` read it. The GUI no longer exposes a "Launch
after boot" field: Play always starts `com.mojang.minecraftpe`, while the arrow
menu beside Play boots the same installation without an app so the Android home
screen is reachable. Play also scopes the guest immersive bar override to that
package, so Minecraft runs fullscreen without the status and navigation bars.
Once Minecraft launches, Play pins the Minecraft task with `am task lock`, so
pinned lock-task mode blanks the status bar, hides notifications and heads-up
alerts, blocks shade expansion, and disables Home, Recents, and Back. Android's
built-in long-press Back+Recents escape remains available, so the pin is a
strong guard rail rather than a device-owner lockdown; closing the play window
shuts the emulator down. Gaming mode adds pointer capture and a wildcard guest
bar override.

`bdctl emulator play` and the GUI's Play action use scrcpy by default. The
launcher first looks for scrcpy in the project runtime and on `PATH`; it prefers
an SDL2-based 3.x client and, if none is present, downloads the pinned v3.3.4
release into `runtime/scrcpy/<version>`, verified against the SHA-256 digest
published by GitHub. It boots the emulator headless and attaches a scrcpy client with
`--keyboard=uhid`, `--mouse=uhid`, and, on scrcpy 3+, `--gamepad=uhid`, so
Android sees real UHID devices rather than the emulator window's keyboard and
touch translation. The guest boots with `hw.audioOutput=yes`, no `-no-audio`
flag, and headless launches keep the regular QEMU binary with `-qemu -display
none`, so guest audio reaches the host PulseAudio sink through the emulator
even though scrcpy itself carries no audio (its own capture path
needs Android 11+ and this AVD is Android 10). scrcpy's clipboard autosync is
left enabled, so copying text on the host updates the guest clipboard and
copying in the guest updates the host clipboard. The video preset is selectable
in Settings and through `bdctl emulator play --quality`: auto (default),
performance (960 px / 30 fps / 6 Mbps), balanced (1280 px / 60 fps / 12 Mbps),
high (1920 px / 60 fps / 32 Mbps), or ultra (2560 px / 60 fps / 48 Mbps). The
guest encodes the stream in software, so a larger stream steals vCPU time from
the game and adds latency.

Play's guest memory profile is independent of the AVD configuration. The
emulator's `-memory` and `-cores` flags override `hw.ramSize` and
`hw.cpu.ncore` for one session without rewriting `config.ini`, so a 4 GiB host
can run the same installation with a smaller guest and `bdctl emulator run`
still boots the configured resources. `Auto` (the default) keeps about
2.5 GiB outside the guest for the desktop, scrcpy, and QEMU, clamps the result
between 1536 MiB and 4096 MiB, and limits the guest to four vCPUs and to the
AVD's own caps; on a 4 GiB host it resolves to 1536 MiB / 2 vCPU, on a 6 GiB
host to 3584 MiB, and on larger hosts to 4096 MiB. `Compact` always uses
1536 MiB / 2 vCPU, `Balanced` 3072 MiB / 4 vCPU, and `Full` passes no
override. `Compact`, and `Auto` below 6 GiB of host RAM, also apply guest-side
low-memory tuning: the background-process cache is set to zero, the
cached-app freezer is enabled, and `pm trim-caches` and `am kill-all`
run before the game starts. Foreground apps, the Play Store, Google Play
services, and the game remain unaffected. The resolved guest plan is logged
and shown on the Play page; `bdctl emulator play --memory
auto|compact|balanced|full` exposes the same choice. A profile never enlarges
a guest beyond the AVD's configured RAM and vCPUs.

`auto` reads the host's logical CPU count and total RAM (from
`std::thread::available_parallelism` and `/proc/meminfo`) plus the guest memory
and vCPU plan resolved for this session, then resolves to balanced when the
host has at least six logical CPUs and 7 GiB of RAM, the guest has at least two
vCPUs, two host cores and 4 GiB of RAM remain outside the guest, and the guest
memory fits alongside that reserve. On the 16-CPU / 13.4 GiB development host
with its resolved 4 GiB / 4 vCPU guest, that resolves to balanced. Otherwise it
resolves to
performance, which is the safer choice for a four-core laptop, a one-vCPU AVD,
or a guest that would claim most of host memory. Unknown host memory (platforms
this build cannot read) never forces a downgrade. Auto never selects high or
ultra: those measured slower on a fast host because the guest spends more vCPU
time on software encoding (about 68 ms at 1920 px versus 49 ms at 1280 px), so
they stay explicit choices for sharpness. The selected preset is logged at
launch with the detected CPU, RAM, and AVD vCPU counts.

Fullscreen launches also rewrite the AVD panel to the monitor aspect
ratio, capped by the resolved preset (Auto and Balanced/High 1920x1080,
Performance 1280x800, Ultra 2560x1600), so the display fills the monitor
instead of letterboxing. The Auto cap follows whichever preset it resolved to.
`emulator play` resolves `--gpu auto` to the host GPU; only `emulator run
--headless` keeps the conservative swangle default.

Play also matches the guest display refresh rate to the host monitor when the
monitor runs faster than 60 Hz, by passing the emulator `-vsync-rate` capped at
120 Hz. SurfaceFlinger then composes on the monitor cadence, so a 60 fps game's
newest frame reaches the encoder on the next vsync instead of waiting up to a
full 60 Hz interval. The flag is omitted on 60 Hz and unreadable monitors, and
never exceeds the monitor rate because the emulator documents higher guest
rates as undefined. Measured against a 1728x1080 guest on a 120 Hz host, reading
the age of the newest frame in the scrcpy window (a guest `Date.now()` timecode
band decoded from the X11 window, 60 fps, H.264, software decode), the 60 Hz
guest was bimodal at 66-83 ms for a 1280 px stream while the 120 Hz guest held
46-48 ms; at native 1728 px the two ranges overlapped at roughly 62-82 ms
(medians 79 ms and 74 ms), because the encoder is the bottleneck there. Running
the real `bdctl emulator play` path with the new argv measured 49 ms at balanced
(1280 px) and 68 ms at high (native) on this host, so the smaller stream remains
the larger lever.

`bdctl emulator play --windowed` and the GUI's "scrcpy UHID mouse, keyboard, and
gamepad" checkbox off use the emulator window instead. Keyboard input works,
but the emulator window maps mouse clicks to touches and no UHID devices reach
the guest, so games that expect a real mouse will not see one. This mode is a
fallback for when scrcpy cannot be installed. If scrcpy is missing on a default
launch, the launcher logs the error and boots the emulator window, entering
gaming mode automatically after boot (pointer capture plus immersive bars).
Nothing is installed system-wide.

Play also normalizes picture and sound before the game comes forward. The
guest display is pinned to `screen_brightness=255` with automatic brightness and
Night Light off — the scanned image shipped at 102/255, which crushed shadow
detail in every captured frame.

Color accuracy required pinning the client, not the encoder. The emulator's
software H.264 encoder always converts RGB to BT.601 limited-range YUV and
leaves the SPS `video_signal_type` unset, so the stream carries no VUI matrix or
range. The encoder also ignores the `color-range`, `color-standard`, and
`color-transfer` codec options, and its matrix stays BT.601 from 1280x800
through 2560x1600. scrcpy 4.0 migrated from SDL2 to SDL3; SDL3 maps an
unspecified colorspace to BT.709 limited and visibly shifts every hue, while the
SDL2 renderer uses BT.601 limited and matches the stream. Play therefore prefers
an SDL2-based 3.x client and downloads the pinned v3.3.4 release when none is
available. Measured against the guest's `screencap` output, scrcpy 3.3.4 renders
the six test primaries with a maximum channel error of 1/255; scrcpy 5.0.1
renders green as 206 instead of 255 and red with 30 points of extra green. The
Play argv deliberately passes no color codec options, because forcing full-range
BT.709 would disagree with the SDL2 matrix on any encoder that honors the
request. A newer client selected through `BEDROCKDROID_SCRCPY` still works but
Play warns about shifted colors. scrcpy 5+ defaults to VAAPI hardware decoding,
but this host's VAAPI driver does not expose the Constrained Baseline profile
emitted by the guest's software encoder; FFmpeg logs a profile error and a
failed hwaccel init on every connection before falling back to software. Play
passes `--hwdec=disabled` on 5+ so the stream goes straight to the software
decoder; the pinned 3.3.4 client decodes in software already.
Guest `volume_music`, `volume_system`, and
`volume_notification` are set to 15, and the emulator's PulseAudio sink input on
the host is set to 150% and unmuted with `pactl`; a missing or failing `pactl`
only produces a warning. Together these bring gameplay audio up to the level of
other desktop applications.

Before starting the target app, Play trims the guest to the packages a
single-game kiosk needs. Two lists drive this. The first is removed outright
with `pm uninstall --user 0`: Calendar, the AOSP camera, Android Auto
(`com.google.android.projection.gearhead`), Gmail, Maps, the Google app and its
voice-search entry points, Speech Recognition & Synthesis, YouTube, Play
Books/Music/Movies, Drive, Messages, Duo, Deskclock, Photos, Dialer, Markup,
Sound Picker, and AR Core. `pm uninstall --user 0` drops the per-user install
and its data while the read-only system-image copy keeps the APK, so
`restore-apps` reinstalls everything offline with `pm install-existing`. The
second list is disabled with `pm disable-user`: the bundled IMEs, Chrome, the
print stack, cell broadcast and carrier stubs, Traceur, dynamic-system and
managed-provisioning tooling, emulator multi-display, wallpaper pickers, and
other optional system apps. Google Play services (`com.google.android.gms`), the
Play Store (`com.android.vending`), Minecraft, and every core Android service
stay enabled. Both forms persist for the owner user, so the guest stays trimmed
across boots and Play skips packages that are already in the requested state.
`am kill-all` and `pm trim-caches 64M` run after removal so cached processes
release their pages immediately.

The home launcher is never disabled or uninstalled. Play enables
`com.google.android.apps.nexuslauncher` and `com.android.launcher3`, then runs
`am force-stop` on them every session, including when app freezing is off, so
the process cannot remain resident behind the pinned game while the later
emulator-window session still has a home screen. Non-Play launches
(`bdctl emulator run` and the GUI window path) call `ensure_launch_packages`
after boot to re-enable the game, Play services, the store, and the launcher;
this repairs an AVD that an older build left with the launcher disabled. Frozen
apps stay frozen in those sessions: that is the requested kiosk state.
`tune_interactive` also caps `background_process_limit` to one and turns off
account sync and Wi-Fi scanning for the same reason. Kernel-level tuning (zram,
lowmemorykiller sysfs) is not available: this is a user build with an
unprivileged ADB shell, so the app-layer cleanup is the effective control. Pass
`bdctl emulator play --no-freeze` to leave the guest untouched, or run
`bdctl emulator restore-apps --avd NAME` to reinstall the removed apps and
re-enable the frozen set. Restore uses `pm enable` without `--user`, which is
the form that persists for system apps, and waits for PackageManagerService to
flush its state before shutting the guest down.

Long-session responsiveness is improved without claiming a new renderer: the
launcher disables boot animations and metrics, disables both cameras, keeps the
guest awake with an effectively infinite screen timeout, and zeroes the window,
transition, and animator animation scales. Software renderers can still be slow;
the graphics selector makes that trade-off explicit.

Per-game input remapping and display embedding remain deferred. Embedding the
emulator inside a Tauri window may require a native child window or a streaming
surface, and controller mapping profiles need the guest-side input path to be
validated first.

### Google Play and Play Integrity

Google Play system images are SDK components with redistribution restrictions,
and Play certification/Play Integrity may reject a non-certified virtual device.
The API 29 image boots with `com.android.vending` and
`com.google.android.gms`, but the store has not been signed into, Play
certification has not been checked, and Minecraft delivery/execution has not
been attempted. BedrockDroid must not implement a bypass; these are gating
tests, not assumed capabilities.

### Architectures

- Linux x86_64 with KVM is verified with an x86_64 Android guest.
- Windows x86_64 and Apple Silicon are untested. Apple Silicon needs an arm64
  guest; x86_64 Android under emulation is not a gaming path.
- 32-bit x86 images are not a credible target for a modern 64-bit game unless
  the current Play build still ships a compatible ABI. That must be verified,
  not assumed.
- The removed API 21 image was both old and emulator-only; the current target is
  Android 10 (API 29) x86_64.

## Future interfaces

The following are intentionally deferred:

- `EmulatorBackend` trait, AVD delete/repair/snapshots, and a persistent device
  registry.
- Play certification/Play Integrity testing and a compliant contract with Play.
- Hardware Vulkan performance/soak testing across GPU vendors; the selector
  exists, but no gaming-performance claim is made yet.
- Generic component catalog/update policy beyond the fixed QEMU,
  Android Emulator, platform-tools, and system-image flows.
- Download cancellation and independent metadata/signing-root pinning.
- Tauri commands/events and a typed state machine, plus display embedding.
- Input profile schema and resolution-independent coordinate mapping.
- Storage broker restricted to user-approved directories.
- Support bundle generation with redaction.

## Related documents

- [compatibility.md](compatibility.md) - tested host matrix and blockers.
- [security.md](security.md) - threat model and controls.
- [decisions/](decisions/) - recorded architecture decisions.
