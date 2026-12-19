<p align="center">
  <img src="app/views/bdgui/assets/logo.svg" width="160" height="160" alt="BedrockDroid logo">
</p>

# BedrockDroid

**[Download compiled builds](https://othmaneregragui.github.io/BedrockDroid/)** ·
[Releases](https://github.com/OthmaneRegragui/BedrockDroid/releases) ·
[Source](https://github.com/OthmaneRegragui/BedrockDroid)

BedrockDroid is a Rust-first Android gaming environment manager. It provisions
an official Android Emulator virtual device, manages its lifecycle, connects
over ADB, and keeps every runtime, image, AVD, download, and log inside a single
project-local home directory.

This revision is a **feasibility proof of concept with a verified Android path**.
It is not a finished desktop product: custom input remapping, display embedding,
Play certification, and Minecraft execution are not implemented or verified.
Automatic host input integration forwards mouse, keyboard, and gamepad through
scrcpy UHID. scrcpy is downloaded into the project runtime on first use, and a
system scrcpy on `PATH` is also accepted.

Interfaces available today:

- **`bdgui`** - a native egui launcher for creating, editing, launching, and
  stopping project-local AVDs. It checks the official GitHub releases on
  startup, offers a download prompt when a newer version exists, and includes
  an Updates section in Settings with a manual check and ignore controls.
- **`bdctl`** - a diagnostics and automation CLI that drives the same
  controller crates.
- **`run-ui.sh`** - opens `bdgui` on a desktop session and falls back to a
  whiptail/dialog menu on headless hosts.

Every mutable artifact lives under `./.bedrockdroid` by default (override with
`--home` or `BEDROCKDROID_HOME`). Existing Android SDK, AVD, Android Studio,
and ADB installations are never selected or modified.

## Current status

Verified on the development host (Fedora 44, Linux x86_64, AMD-V, KVM):

| Area | Status |
| --- | --- |
| Host, virtualization, QEMU, and ADB diagnostics | Working |
| Contained Alpine QEMU provisioning and QMP smoke lifecycle | Working |
| Official platform-tools provisioning and private ADB server | Working |
| Project-local disk image creation and import | Working |
| Official system-image catalog, license gate, and install | Working |
| Official Android Emulator provisioning | Working |
| Project-local AVD create/update/list | Working |
| Android 10 (API 29) Google Play x86_64 boot and ADB | Working |
| Selectable renderers (`auto`, `host`, `swangle`, `lavapipe`, ...) | Working |
| Orientation locking, per-AVD auto-run, package-scoped immersive bars, kiosk task pinning | Working |
| Guest audio output to the host PulseAudio sink (windowed and headless) | Working |
| Native launcher (`bdgui`) | Working |
| `emulator play` with scrcpy UHID input (mouse, keyboard, gamepad) | Working; guest audio reaches the host through the emulator; clipboard sync is bidirectional |
| Optional direct emulator window (`--windowed`) | Working; keyboard only, mouse clicks map to touches |
| Play-time guest cleanup (uninstall heavy apps, disable optional system apps) | Working; `--no-freeze` opts out, `emulator restore-apps` reinstalls and re-enables |
| Play-time guest memory/CPU profile | Working; `--memory auto` gives a 4 GiB PC 1.5 GiB / 2 vCPU with aggressive guest memory tuning, larger hosts up to 4 GiB / 4 vCPU, `full` keeps the AVD configuration |
| Play-time color and volume tuning | Working; full-brightness guest, BT.601-limited stream rendered exactly by the pinned SDL2 scrcpy 3.3.4 client, max guest streams, monitor-matched guest vsync, 150% host sink |
| Tauri UI, display embedding, custom input remapping | Not implemented |
| Play sign-in, Play certification, Play Integrity | Not implemented or verified |
| Minecraft delivery or execution | Not verified |
| Windows and macOS support | Untested |

The Android guest boots the Google APIs/Google Play packages, but that only
proves the packages are present. Play certification, account sign-in, and
Minecraft licensing on a virtual device remain gating tests. BedrockDroid does
not implement certification bypasses and does not bundle or redistribute
Google system images.

See [docs/compatibility.md](docs/compatibility.md) for the full evidence matrix,
verified versions, and known rendering failures.

## Requirements

- Linux x86_64 with hardware virtualization (AMD-V or VT-x), a loaded KVM
  module, and access to `/dev/kvm`. KVM is required for a usable Android guest;
  TCG is a diagnostic-only path.
- Rust 1.98.0 or newer via `rustup`. The repository pins the toolchain in
  `rust-toolchain.toml`.
- A Wayland or X11 desktop session to use `bdgui`.
- `scrcpy` 3 or newer for UHID input integration. Play downloads the latest
  official scrcpy release into the project runtime on first use unless the GUI's
  "scrcpy UHID mouse, keyboard, and gamepad" option is off or
  `bdctl emulator play --windowed` is passed. A system scrcpy on `PATH` is used
  when it is new enough. scrcpy 2 supports UHID keyboard and mouse; gamepad
  forwarding needs 3. Guest audio reaches the host through the emulator in
  either mode; scrcpy carries video, input, and clipboard sync (copy and paste
  text between host and guest in both directions). Without scrcpy, Play falls
  back to the emulator window, where the keyboard works but mouse clicks map to
  touches and gamepads are not forwarded.
- `whiptail` or `dialog` if you use the shell UI fallback.
- No system Android SDK, AVD, emulator, or ADB installation is required. All
  components are provisioned into the project home from official repositories
  after their licenses are accepted.

## Quick start

```bash
# From the repository root
./run-ui.sh
```

On a graphical session, `run-ui.sh` builds `bdgui` if necessary and opens the
launcher window. On a headless session, or with `BEDROCKDROID_SHELL_UI=1`, it
opens the whiptail/dialog menu instead.

### Build manually

```bash
cargo build --release
./target/release/bdgui --home ./.bedrockdroid
./target/release/bdctl --help
```

Build output is `target/release/bdctl` and `target/release/bdgui`.

### Provision and boot the verified Android path

Run these in order. Each Google component prints its official license and
requires explicit acceptance:

```bash
B=./target/release/bdctl

# 1. Check host and virtualization readiness
$B doctor

# 2. Install official platform-tools and start the private ADB server
$B runtime provision adb --accept-license
$B adb probe

# 3. Install the official Android Emulator
$B emulator install --accept-license
$B emulator status

# 4. Install the official Android 10 Google Play x86_64 system image
$B android install --api 29 --tag google-play --abi x86_64 --accept-license
$B android installed

# 5. Create a project-local AVD (landscape panel, per-AVD auto-run)
$B emulator avd create \
  --name bd-api29 \
  --api 29 \
  --tag google-play \
  --abi x86_64 \
  --memory-mib 2048 \
  --cpus 2 \
  --disk-gib 6 \
  --orientation landscape \
  --gpu auto \
  --auto-run com.android.settings

# 6. Launch it windowed; the command stays attached until the window closes or Ctrl-C
$B emulator run --avd bd-api29 --gpu auto

# Play boots headless, attaches scrcpy for real UHID mouse, keyboard, and
# gamepad input, and starts the configured app. Guest audio reaches the host
# through the emulator, and clipboard text is synced both ways between host
# and guest. `--quality` caps the guest panel used by fullscreen
# launches: auto (default; detects host CPUs and RAM plus the resolved guest
# and picks balanced when there is headroom, otherwise performance),
# performance 1280x800, balanced/high 1920x1080, ultra 2560x1600.
# `--memory` sizes the guest for this session only: auto (default), compact,
# balanced, or full. Auto keeps about 2.5 GiB outside the guest, so a PC with
# 4 GiB of RAM gets 1536 MiB and two vCPUs with aggressive guest memory
# tuning; a 6 GiB PC gets 3584 MiB; larger hosts stop at 4096 MiB and four vCPUs.
# Full keeps the AVD's configured RAM and vCPUs.
$B emulator play --avd bd-api29 --gpu auto --quality auto --memory auto

# Optional: use the emulator window instead. Keyboard works, but mouse clicks
# map to touches and no UHID devices reach the guest.
$B emulator play --avd bd-api29 --windowed --gpu auto --quality auto

# Play also trims unused guest apps before starting the game. Calendar, Camera,
# Android Auto, Gmail, Maps, the Google app, speech recognition, YouTube, and
# other heavy user apps are uninstalled for the owner user (the system-image
# copy stays, so restore is offline); optional system apps such as the bundled
# IMEs, Chrome, and the print stack are disabled. This can free several hundred
# MB of RAM. Play then force-stops the Android home launcher so it cannot stay
# resident behind the pinned game, pins the guest panel to full brightness,
# renders the guest's BT.601-limited stream with the pinned SDL2 scrcpy client,
# matches the guest vsync to a monitor faster than 60 Hz, maxes guest audio
# streams, and raises the emulator's host sink to 150%. Google Play services, Play Store, and the game
# are left enabled, and non-Play launches re-enable the launcher so the
# emulator window still reaches a working home screen. Opt out of guest cleanup
# with --no-freeze, and reinstall/re-enable everything later with:
$B emulator restore-apps --avd bd-api29

# Low-memory PCs: use --memory auto (the default) or --memory compact, keep the
# scrcpy quality on auto/performance (a smaller stream spends less guest CPU on
# software encoding), and leave the emulator otherwise idle. Memory overrides
# apply to this session only and never rewrite the AVD, so `emulator run` still
# boots the configured RAM and vCPUs. Measured guest plans: 4 GiB host -> 1536
# MiB / 2 vCPU + guest memory tuning, 6 GiB host -> 3584 MiB / 4 vCPU, 8 GiB host -> 4096
# MiB / 4 vCPU. The Play Store, Google Play services, WebView, the package
# installers, and Minecraft stay enabled in every profile.
$B emulator play --avd bd-api29 --memory compact

# Headless alternative (auto maps to swangle in headless mode)
$B emulator run --avd bd-api29 --headless --gpu auto

# Inspect the running guest from another terminal
$B adb info --serial emulator-5554
```

In the GUI, **Play** always boots the selected installation and starts
Minecraft. The arrow beside Play opens the same installation without starting
Minecraft, so the Android home screen is reachable. Play hides the Android
status and navigation bars only while Minecraft is in front; other apps keep
them. It also pins Minecraft's task to the screen: the status bar is blanked,
notifications and heads-up alerts are hidden, the shade cannot be opened, and
Home, Recents, and Back are disabled. Android's long-press Back+Recents escape
still works, and closing the play window ends the session. Settings exposes
the scrcpy stream quality and a UHID input toggle; fullscreen mode rewrites the
guest panel to the monitor aspect ratio so the game fills the screen.

### Access Android files from the PC

The Play page has a **PC file access** panel with two buttons for each curated
folder: **Open in Android** syncs the staged PC files into the guest and opens
that folder in Android's file manager; **Open on PC** syncs the guest files into
the staged folder and opens it in the PC's file manager. The folders are
**Downloads** (Android's shared `/sdcard/Download`) and **Minecraft** (the app's
external files, including worlds and resource packs). Both sides therefore see
the same files after either button is used. Transfers use the project-local ADB
and stage under `<home>/shared/downloads` and `<home>/shared/minecraft`; guest
paths are restricted to shared Android storage. The CLI exposes the same actions:

```bash
# Inspect the host and guest paths for a folder
$B emulator files info downloads
$B emulator files info minecraft

# Sync in either direction without opening a file manager
$B emulator files pull minecraft --serial emulator-5554
$B emulator files push downloads --serial emulator-5554

# Sync, then open on either side
$B emulator files open-android downloads --serial emulator-5554
$B emulator files open-pc minecraft --serial emulator-5554

# Open a staged folder in the desktop file manager without syncing
$B emulator files open minecraft
```

This is a deliberate copy/sync, not a live mount: the Android Emulator image
does not expose a shared-folder mount, so ADB transfers keep the guest and the
host isolated except for these two folders. Every syncing command needs a
running emulator. **Open in Android** tries several folder-view intents so it
works across Android file-manager builds; if the image has no file manager the
transfer still completes and the log reports the missing viewer.

To read a license without installing anything, use the matching
`--print-license` flag, for example:

```bash
$B android install --api 29 --tag google-play --print-license
```

### Optional: contained QEMU smoke test

This exercises the QEMU process and QMP lifecycle only. A blank disk does not
boot Android:

```bash
$B runtime provision qemu
$B qemu probe
$B image create demo.img --size-gib 1
$B vm smoke --image demo.img --accel auto --display none
```

Stock QEMU cannot boot the official Android system images because they target
the Android Emulator's ranchu/goldfish hardware. The contained QEMU runtime is
kept for diagnostics and QMP smoke testing; the Android path uses the official
Android Emulator.

## CLI overview

```text
bdctl [--home DIR] [--log-format pretty|json] <command>

  doctor [--json]                  Host, virtualization, QEMU, ADB report
  qemu probe [--json]              QEMU version, accelerators, displays
  vm smoke --image FILE ...        QEMU lifecycle through QMP
  adb probe|info|wait ...          Serial-targeted ADB diagnostics
  runtime status|provision|import  Project-local component management
  image create|list|import         Project-local disk images
  android catalog|install|installed
                                    Official Google system images
  emulator plan|install|status|avd|run|play|restore-apps
                                    Android Emulator and project AVDs
  emulator files info|pull|push|open|open-android|open-pc
                                    Sync and open Download/Minecraft folders
```

Use `--json` on read-only commands for machine-readable output. Logs go to
stderr so JSON on stdout stays clean.

Renderer values accepted by `--gpu`:

| Value | Use |
| --- | --- |
| `auto` | Emulator-selected; normally the host GPU (headless maps to `swangle`) |
| `host` | Host OpenGL and hardware Vulkan |
| `swangle` | ANGLE GLES over SwiftShader, SwiftShader Vulkan |
| `swiftshader` | Google software GLES/Vulkan |
| `lavapipe` | Mesa software Vulkan |
| `software` | Emulator default software renderer |

Software renderers work but are not a hardware-acceleration or
gaming-performance claim.

## Project home layout

All state is contained under `BEDROCKDROID_HOME` (default `./.bedrockdroid`):

```text
.bedrockdroid/
|-- runtime/        Contained QEMU runtime and platform-tools
|-- sdk/            Official Android Emulator and installed system images
|-- avd/            Project-local AVD definitions and data
|-- images/         Project-local disk images
|-- downloads/      Resumable downloads and extraction staging
|-- runs/           Per-run emulator/QEMU logs
|-- logs/           Application logs
|-- tmp/            Temporary files and emulator crash data
|-- android-home/   Private HOME state for ADB
|-- android-user/   Private ANDROID_USER_HOME
|-- shared/         Staged Downloads/Minecraft files copied with the guest
|-- run-ui.conf     Saved shell UI configuration
`-- launcher-settings.json
                    Saved GUI renderer preference
```

The home is rejected if it falls inside a known Android SDK, AVD, or Android
Studio directory. Layout directories are created with mode `0700`, and symlink
escapes are checked.

## Architecture

The Cargo workspace is organized by MVC-style responsibility instead of a flat
crate list:

```text
app/
|-- models/          Domain state, validation, external gateways
|   |-- bd-home/           Project home layout, containment, ADB port
|   |-- platform/          Host and virtualization probing
|   |-- emulator-api/      Shared emulator types (VM spec, acceleration)
|   |-- emulator-qemu/     QEMU discovery, arguments, QMP, lifecycle
|   `-- android-adb/       ADB discovery, parsing, boot readiness
|-- controllers/     Workflows that combine models
|   |-- app-core/          Doctor report and composition
|   |-- emulator-android/  AVD specification and Android Emulator lifecycle
|   `-- provision/         Verified downloads and component installation
`-- views/           Presentation only
    |-- bdctl/             Command-line interface
    `-- bdgui/             Native egui launcher
```

Dependencies flow downhill: `views -> controllers -> models`. Views do not
reach around a controller for multi-step workflows.

Inside `bdgui`, `main.rs` is startup only, `model.rs` owns state and background
jobs, `controller.rs` owns workflows, and `view.rs` owns rendering. Inside
`bdctl`, `cli.rs` defines the clap schema and `commands/` holds one module per
feature area.

The full design, data flows, and deferred interfaces are documented in
[docs/architecture.md](docs/architecture.md).

## Security model

The implemented code follows these invariants:

- **No shell interpolation.** QEMU, the Android Emulator, and ADB are launched
  with argv vectors, never `sh -c` or concatenated strings.
- **Project containment.** Every mutable path is under the project home, with
  `0700` directories, symlink-escape checks, and guarded tree removal.
- **Private ADB.** The project ADB server uses private homes and a
  home-derived unprivileged port; it never attaches to the shared server on
  port 5037. Device commands require an explicit serial via `-s`.
- **Isolated emulator environment.** The emulator receives private `HOME`,
  SDK/AVD/emulator homes, temp directories, and ADB port. It never reads or
  modifies host AVDs or a host SDK.
- **Verified downloads.** Google artifacts are checked against published size
  and SHA-1 before installation; Alpine packages use `apk` signature
  verification. Partial downloads are never treated as installed.
- **License gates.** Platform-tools, the Android Emulator, and system images
  require explicit license acceptance before download.
- **No credentials.** No Google account, Play token, or Minecraft credential is
  collected or stored.
- **No elevated privileges.** Emulator and QEMU run as the invoking user.

See [docs/security.md](docs/security.md) for the threat model and remaining
gaps.

## Limitations and non-goals

- No Tauri UI, display embedding, custom input remapping, or storage broker yet.
  Automatic input integration forwards host mouse, keyboard, and gamepad through
  scrcpy UHID and downloads scrcpy into the project runtime; per-game input
  profiles are not implemented.
- No Play sign-in, certification, or Integrity bypass. These are explicit
  non-goals; the project stops at the documented blockers and supports only
  lawful alternatives.
- No Minecraft download, installation, or execution claim. Google Play images
  are installed only through the official emulator after license acceptance,
  and the store has not been signed into on the verified guest.
- Windows and macOS paths are cfg-gated but untested. Apple Silicon would need
  an arm64 guest.
- Software renderers can be slow. Headless `auto` is mapped to `swangle`
  because `auto` crashes with `SIGSEGV` in headless mode on emulator 37.2.13.
- Fullscreen launch control is not offered: this emulator build rejects
  `-full-screen` and drops EWMH fullscreen when it resizes back to the guest
  aspect ratio. Use the host window manager instead.
- The contained QEMU runtime exposes only the `none` display backend, which is
  a packaging limitation.

## Development

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The workspace forbids `unsafe_code` and enables clippy `all` and `pedantic`
warnings with a small set of documented allowances.

## Documentation

- [docs/architecture.md](docs/architecture.md) - repository layout, data flows,
  component map, and deferred work.
- [docs/compatibility.md](docs/compatibility.md) - tested host matrix, verified
  versions, rendering findings, and test log.
- [docs/security.md](docs/security.md) - assets, trust boundaries, controls,
  and threats.
- [docs/decisions/](docs/decisions/) - recorded architecture decisions.

## License

MIT. See [LICENSE](LICENSE).

Android SDK components, Android system images, Google Play, and Minecraft are
governed by their own licenses and terms. BedrockDroid downloads them only from
official sources on explicit user request and does not redistribute them.
