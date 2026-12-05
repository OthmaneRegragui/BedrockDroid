# Compatibility matrix and feasibility findings

Status values used below:

- **Verified** - executed on the stated host/image.
- **Untested** - code or upstream capability exists, but this project has not
  executed it.
- **Blocked** - cannot proceed without an external legal or technical decision.
- **Not implemented** - no code path yet.
- **Unsupported** - known not to work for the intended use.

Last updated: 2026-11-19.

## Host matrix

| Host | Accelerator | App detection | QEMU probe | QEMU lifecycle | Android guest | Status |
| --- | --- | --- | --- | --- | --- | --- |
| Linux x86_64 (Fedora 44, AMD-V) | KVM | Verified | Verified (contained QEMU 11.0.3) | Verified with blank disk | Verified: Android 10 (API 29) Google Play x86_64 | Boot, ADB, XWayland window, Play Store/GMS packages, clean shutdown, selectable renderers (`host`, windowed `auto`, `lavapipe`, headless `swangle`), landscape lock, per-AVD auto-run, and immersive system-bar hiding verified with emulator 37.2.13 |
| Linux x86_64 | TCG | Verified indirectly | Verified | Untested | Not viable for gaming | Diagnostic only; the Android route requires KVM |
| Windows x86_64 | WHPX | Not implemented | Untested | Untested | Untested | Code is cfg-gated but the Android Emulator route has not run on Windows |
| macOS Intel | HVF | Probe implemented via `sysctl kern.hv_support` | Untested | Untested | Untested | No hardware test |
| macOS Apple Silicon | HVF | Probe implemented via `sysctl kern.hv_support` | Untested | Untested | Untested | Requires an arm64 Android guest; no claim |
| Other | - | Unknown | - | - | - | Unsupported/unknown |

A host is not "supported" because the crate compiles. It needs a clean-machine
manual test of install, boot, display, ADB, and the actual intended workload.

### Verified development-host facts

```text
OS:             Fedora Linux 44 (Workstation Edition), kernel 7.2.10
Architecture:   x86_64
CPU extension:  AMD-V (svm)
/dev/kvm:       present, character device, open read/write
QEMU:           11.0.3, project-contained Alpine musl runtime
QEMU path:      .bedrockdroid/runtime/qemu-root/usr/bin/qemu-system-x86_64
QEMU loader:    .bedrockdroid/runtime/qemu-root/lib/ld-musl-x86_64.so.1
Accelerators:   tcg, mshv, nitro, xen, kvm
Displays:       none
ADB:            1.0.41 (platform-tools 37.0.3-16887417), project-contained
ADB server:     private port 27252, not the shared port 5037
Android Emu:    37.2.13 (build 16740729), project-contained
Desktop:        Wayland session with XWayland
GPU:            AMD HawkPoint1 integrated graphics
Renderer:       selectable; host, auto (windowed), lavapipe, and swangle verified
```

`bdctl runtime provision qemu` installed 54 Alpine packages (84.2 MiB) and
`bdctl qemu probe` verified the bundled musl loader invocation. `bdctl vm smoke`
used `-accel kvm`, a blank 1 GiB raw disk, `-display none`, 2 GiB RAM, and
2 vCPUs. QMP reported `running`; `quit` was graceful; QEMU exited successfully.
This verifies the process/QMP path, not guest boot or rendering.

The contained QEMU package set exposes only the `none` display backend. That is
a packaging limitation, not proof that QEMU cannot provide GTK/SDL on this host;
a graphics-capable build or additional packages are required before a display
path can be tested.

`bdctl runtime provision adb --accept-license` installed platform-tools 37.0.3
with SHA-1 `e1579b288a7ae4e9bc28dedec6a154d78b3c04ed`. `bdctl adb probe` started
a separate ADB server with `HOME=.bedrockdroid/android-home`,
`ANDROID_USER_HOME=.bedrockdroid/android-user`, `TMPDIR=.bedrockdroid/tmp`, and
`ANDROID_ADB_SERVER_PORT=27252`. The pre-existing server on 5037 remained
running and was not queried as a target.

`bdctl emulator install --accept-license` installed Android Emulator 37.2.13
from Google's stable channel. The 349,658,551-byte archive was verified against
SHA-1 `f41f9e31eb5ca64926603c03265c50bbc0ff4172` and extracted under
`.bedrockdroid/sdk/emulator`. `bdctl emulator run` launched the project-local
`bd-api29` AVD with a private `HOME`, `ANDROID_AVD_HOME`,
`ANDROID_EMULATOR_HOME`, `ANDROID_SDK_ROOT`, `TMPDIR`, `ANDROID_TMP`,
`TEST_TMPDIR`, and ADB port 27252. The real XWayland window title was
`Android Emulator - bd-api29:5554`.

## Acceleration notes

| Facility | QEMU support | BedrockDroid status | Notes |
| --- | --- | --- | --- |
| KVM | Yes on Linux | Verified | Requires CPU virtualization, kernel module, `/dev/kvm`, and permissions. AppImage cannot supply kernel support. |
| WHPX | Yes on Windows | Detection not implemented | Requires Windows Hypervisor Platform and firmware virtualization. Conflicts with other hypervisors need testing. |
| HVF | Yes on macOS | Detection implemented, not run | Apple Silicon requires an arm64 guest. Intel macOS needs a separate image. |
| TCG | Yes | Explicit diagnostic path only | Too slow for a gaming claim. The CLI never silently falls back to TCG. |

Upstream reference: QEMU system invocation documentation lists `kvm`, `xen`,
`hvf`, `whpx`, and `tcg` accelerators
(<https://www.qemu.org/docs/master/system/invocation.html>, accessed
2026-11-18).

## Android guest image findings

### Local SDK image (historical spike, not used by the product)

The development host had this Android SDK package installed:

```text
system-images;android-24;google_apis_playstore;x86
Android 7.0 (API 24), 32-bit x86, Google Play image
```

It was used only to attempt a local feasibility test. It is not redistributed by
this repository.

Observed Android Emulator behavior:

- Android Emulator 37.1.11.0.
- A disposable AVD (`bd-api24-test`) was created from the SDK image, separate
  from the user's existing AVD.
- With `-no-window -no-snapshot -no-audio -no-boot-anim -gpu swiftshader_indirect`,
  the emulator process was killed by `SIGSEGV` during display/render
  initialization, before ADB attached.
- With `-gpu off` and `-no-qt`, it also hit `SIGSEGV` at startup.
- A second, minimal AVD with a 320x640 display, no Pixel profile, `-no-skin`,
  `-no-qt`, and `-gpu off` also hit `SIGSEGV` at startup. This makes a
  resolution/skin-only cause unlikely.
- No Android boot completion, screenshot, or ADB connection was achieved.

This is a local host/emulator finding, not proof that the image cannot boot on
another host or with a different emulator build. The image was not used by the
product. The project later verified the Android Emulator path with the official
API 29 image below.

The image is also a poor Minecraft target: API 24 (Android 7.0) and 32-bit x86
are old. Current Minecraft requires verification against a real authorized
installation; no minimum OS or ABI claim is made here.

### Project-installed official Google Play image (API 29) - verified

The project switched from API 21 to Android 10 (API 29) and removed the old
image and AVD. `bdctl android install --api 29 --tag google-play --abi x86_64
--accept-license` downloaded the official Google Play x86_64 system image,
revision 9.0.0, verified the 1,328,071,660-byte archive against SHA-1
`96569c901288b5c29f3699c481ac491eadf368d1`, and extracted it under:

```text
.bedrockdroid/sdk/system-images/android-29/google_apis_playstore/x86_64/
  build.prop
  kernel-ranchu
  ramdisk.img
  system.img
  userdata.img
  provision.json
```

The install manifest records `backend: android-emulator`. `bdctl emulator avd
create` created the project-local `bd-api29` AVD with 1080x1920 @ 240 dpi,
2048 MiB RAM, 2 vCPUs, 6 GiB data, `PlayStore.enabled=true`,
`hw.gpu.enabled=yes`, and a selectable `hw.gpu.mode`. The working test AVD was
later tuned to 6 vCPUs and 6144 MiB and normalized to a 1920x1080 landscape
panel.

`bdctl emulator run --avd bd-api29 --gpu host` booted the guest headless, and
`--gpu swangle` booted it headless and windowed; ADB reported:

```text
sys.boot_completed:      1
ro.build.version.release: 10
ro.build.version.sdk:     29
ro.product.cpu.abi:       x86_64
com.android.vending       present (Play Store)
com.google.android.gms   present
```

A real XWayland window titled `Android Emulator - bd-api29:5554` was present,
and `adb exec-out screencap -p` produced a 1080x1920 PNG showing the launcher.
Shutdown through `adb emu kill` exited cleanly. This verifies boot, display, and
ADB plumbing, not Play certification, Minecraft delivery, or gaming performance.

### Stock QEMU versus SDK images

The SDK image directory contains `kernel-ranchu` or `kernel-qemu`,
`ramdisk.img`, `system.img`, and `userdata.img`. These artifacts target the
Android Emulator's ranchu/goldfish virtual hardware. The Android Emulator is a
QEMU derivative with additional devices and graphics transport; a stock QEMU
invocation is not equivalent.

Stock QEMU has **not** booted an Android image in this project. That route is
closed for the official images, and the verified product path is the official
Android Emulator. See
[decisions/0004-android-emulator-backend.md](decisions/0004-android-emulator-backend.md).

### Candidate image families

| Family | License/provenance review | Backend | Graphics | Decision |
| --- | --- | --- | --- | --- |
| Android SDK / Google Play system images | SDK terms restrict redistribution; Play certification review needed | Official Android Emulator verified | Emulator-specific; `swangle` verified | Download only from official Google repositories on user request after license acceptance; no redistribution; API 29 Play boot verified |
| AOSP emulator images | Must verify exact image license and intended use | Android Emulator | Emulator-specific | Not needed for the current Play target |
| Android-x86 derivatives | Per-project license and trademark review needed | Stock QEMU possible | Mesa/GPU support must test | Not selected |
| Other independently distributed Android builds | Per-project review | Possible | Unknown | Not selected |
| Waydroid | Linux-only container approach; separate architecture | N/A | Host Wayland integration | Not compatible with the current cross-platform plan; note as an alternative only |

No approval or license permission is asserted for the unapproved candidate
families in this table.

## Graphics findings

- The verified Android path is the official Android Emulator's window, not the
  contained QEMU display.
- The launcher exposes the emulator's real renderer values: `auto`, `host`,
  `swangle`, `swiftshader`, `lavapipe`, and `software`. Vulkan is reached
  through `host` (hardware), `lavapipe` (Mesa software Vulkan), and `swangle`
  (SwiftShader Vulkan); emulator 37.2.13 has no standalone `vulkan` value.
- Verified boots on this host: `host` headless (clean shutdown), `auto`
  windowed, `lavapipe` windowed, and `swangle` headless. The windowed emulator
  produced a 1920x1080 landscape framebuffer after AVD panel normalization.
- `-gpu auto` in headless mode crashes with `SIGSEGV` in emulator 37.2.13, so
  BedrockDroid maps headless `auto` to `swangle` before spawn.
- Guest audio is enabled with `hw.audioOutput=yes` and no `-no-audio` flag.
  The emulator's dedicated headless QEMU build logs `Could not init 'pa' audio
  driver` and produces no PulseAudio stream here. Headless launches therefore
  keep the regular QEMU binary and pass `-qemu -display none`; a booted guest
  then appears as a `qemu-system-x86_64` sink input on the host. An isolated
  capture of that sink input measured a 440 Hz test tone in the guest at
  RMS 1198, confirming the emulator audio backend reaches PulseAudio. A clean
  `emulator play` scrcpy session with no kiosk lock reproduced the same tone
  (RMS 1198), so scrcpy mode also carries host audio through the emulator;
  scrcpy's own audio forwarding stays off because this AVD is Android 10. An
  earlier reading of RMS 7 was a test artifact: the kiosk lock blocked the tone
  app from coming to the foreground. The direct emulator window maps mouse
  clicks to touches and exposes no UHID devices, so scrcpy remains the default
  play mode for real mouse and keyboard input.
- `-gpu off`, `software`, `swiftshader`, `swiftshader_indirect`, and `guest`
  crashed with `SIGSEGV` during render/ColorBuffer initialization on this host
  in earlier tests. A warning about an unmap inside a protected range appeared
  in the crash path.
- The crashes are a host/emulator/image finding, not a general claim about other
  hosts or emulator versions. Software renderers remain the safe fallback.
- The host is on Wayland with XWayland. The emulator was launched with
  `QT_QPA_PLATFORM=xcb` and rendered in an XWayland window.
- The project-contained QEMU runtime reports only the `none` display backend.
  Only `-display none` was exercised by its smoke test. A pre-existing system
  QEMU installation reports `gtk`, `sdl`, `egl-headless`, `curses`, and
  `spice-app`; BedrockDroid does not use it, and those capabilities must not be
  attributed to the contained runtime.
- Software rendering is acceptable for boot/UI testing but is not a
  hardware-acceleration or gaming-performance claim.

## Long-session and orientation behavior

- After boot the launcher disables auto-rotation, locks the requested
  orientation, sets an effectively infinite screen timeout, keeps the guest
  awake, disables animation scales, disables both cameras, and passes
  `-no-metrics`. This removes the most common "emulator stopped responding"
  appearance caused by display sleep and animations.
- `hw.initialOrientation=landscape` alone is not enough: emulator 37.2.13
  derives the effective orientation from the wide axis of
  `hw.lcd.width`/`height`. A 1080x1920 panel with landscape intent boots
  portrait and reverts ADB rotation a few seconds after boot. AVDs now write a
  wide panel for landscape and migrate legacy mismatched configs before launch.
- `apply_orientation` reads `wm size` to distinguish a native landscape panel
  from a native portrait panel before choosing rotation index `0` or `1`.
  Headless and windowed launches both report a 1920x1080 guest display and a
  1920x1080 screencap after the fix.
- Auto-run is a per-installation AVD parameter, not a global setting. It is
  stored in each AVD's `config.ini` as `bd.autoRunPackage`, written by the
  New/Edit installation forms and by `bdctl emulator avd create/update`, and read
  by both the GUI and `bdctl emulator run` from the selected `AvdSummary`. After
  boot the launcher resolves the package's default activity and starts it with
  `am start -W -n`; `com.android.settings` was verified as an auto-run target.
- Fullscreen launch control was removed. Emulator 37.2.13 rejects the
  `-full-screen` argument, and its Qt window drops the EWMH
  `_NET_WM_STATE_FULLSCREEN` state when it resizes itself back to the guest
  aspect ratio. The launcher therefore exposes no fullscreen arguments or
  runtime toggle; use the host window manager when a fullscreen window is
  needed. Every non-headless launch still hides the Android status and
  navigation bars through `policy_control`, and gaming mode combines pointer
  capture with that bar override.

## Google Play and licensing findings

These are blockers, not implementation details.

1. **Redistribution.** Google Play system images are delivered as Android SDK
   components. The Android SDK terms include:
   > "Except to the extent required by applicable third party licenses, you may
   > not copy (except for backup purposes), modify, adapt, redistribute,
   > decompile, reverse engineer, disassemble, or create derivative works of the
   > SDK or any part of the SDK."

   Source: <https://developer.android.com/studio/terms> (accessed 2026-11-18).
   BedrockDroid must not bundle or redistribute Play images without explicit
   rights.

2. **Intended environment.** Google documents separate Google APIs and Google
   Play system images for the Android Emulator. BedrockDroid now uses the image
   only inside the official Android Emulator. Using it with stock QEMU or
   redistributing it is not claimed or attempted.

3. **Certification and Play Integrity.** Google Play certification and Play
   Integrity are designed to detect altered or uncertified device
   configurations. A virtual device may fail checks even if Play Store installs.
   No bypass will be implemented. Reference:
   <https://developer.android.com/google/play/integrity/overview>.

4. **Account flow.** If a compliant image is available, the user must sign in
   through the official Google interface inside Android. BedrockDroid must never
   collect the password, cookie, refresh token, or session material.

5. **Alternative route.** If no compliant Play image exists, the product must
   state that limitation and support only lawful alternatives. Unofficial GApps
   bundles and certification bypasses are out of scope.

Observed on 2026-11-19: the booted API 29 Play image contains
`com.android.vending` and `com.google.android.gms`. That proves the packages are
present, not that the device is certified or that Play will serve or license
Minecraft. Sign-in, certification status, and Minecraft delivery remain
unverified.

## Minecraft findings

The Google Play listing for Minecraft was checked on 2026-11-18:

- The listing URL uses the package identifier `com.mojang.minecraftpe`:
  <https://play.google.com/store/apps/details?id=com.mojang.minecraftpe>.
- The static page did not expose a reliable minimum-Android or ABI field to the
  fetcher. The listing points to Minecraft's device requirements page:
  <https://help.minecraft.net/hc/en-us/articles/4409172223501>.

Therefore:

- Do **not** hardcode `com.mojang.minecraftpe` as a verified runtime constant
  without checking the installed package and an authorized installation.
- Do **not** claim that any local image can run current Minecraft.
- Do **not** claim that Google Play will deliver or license Minecraft inside a
  virtual device until tested with the user's own account and an approved image.
- Do **not** download APKs from third parties.

The Minecraft Requirements page is JavaScript-driven and did not expose its
content to a static fetch in this environment, so no OS/ABI values are repeated
here.

## Test log

| Date | Test | Result |
| --- | --- | --- |
| 2026-11-18 | `cargo fmt --check` | Pass |
| 2026-11-18 | `cargo clippy --workspace --all-targets -- -D warnings` | Pass |
| 2026-11-18 | `cargo test --workspace` | Pass (suite expanded to 79 tests on 2026-11-19) |
| 2026-11-18 | `bdctl doctor` on Fedora 44 / AMD-V | Pass; contained QEMU + KVM + ADB detected |
| 2026-11-18 | `bdctl runtime provision qemu` | Pass; QEMU 11.0.3, 54 Alpine packages, 84.2 MiB |
| 2026-11-18 | `bdctl qemu probe` through bundled musl loader | Pass; version 11.0.3; displays: none |
| 2026-11-18 | `bdctl vm smoke` with blank raw disk, KVM, QMP | Pass; running -> graceful quit |
| 2026-11-18 | `bdctl runtime provision adb --accept-license` | Pass; platform-tools 37.0.3, SHA-1 verified |
| 2026-11-18 | `bdctl adb probe` with private server | Pass; port 27252, no devices, 5037 untouched |
| 2026-11-18 | `bdctl image create/list` | Pass; 1 GiB sparse raw disk |
| 2026-11-18 | `bdctl android catalog` for Google APIs and Google Play | Pass; Google APIs 21-37 and Google Play 28-37 x86_64 listed |
| 2026-11-18 | `bdctl android install` without license acceptance | Refused after printing official license |
| 2026-11-18 | `bdctl android install --api 21 --tag google-apis` | Pass; SHA-1 verified, 3.5 GiB extracted; later removed |
| 2026-11-18 | Android Emulator API 24 x86 AVD boot (Pixel and minimal/no-skin) | Fail; `SIGSEGV` before ADB |
| 2026-11-18 | Android guest boot under stock QEMU | Not attempted successfully; installed image is emulator-only |
| 2026-11-19 | Remove API 21 AVD/image and install API 29 Google Play x86_64 | Pass; revision 9.0.0, SHA-1 `96569c901288b5c29f3699c481ac491eadf368d1` |
| 2026-11-19 | `bdctl emulator install --accept-license` | Pass; emulator 37.2.13, SHA-1 `f41f9e31eb5ca64926603c03265c50bbc0ff4172` |
| 2026-11-19 | `bdctl emulator avd create --name bd-api29` | Pass; Play enabled, selectable `hw.gpu.mode`, 6 GiB data |
| 2026-11-19 | GUI Settings: select Lavapipe (Vulkan) | Pass; renderer persisted in `.bedrockdroid/launcher-settings.json` |
| 2026-11-19 | GUI Play with saved `lavapipe` + auto-run | Pass; boot, 1920x1080 landscape, Settings resumed, STOP exited code 0 |
| 2026-11-19 | Per-AVD launch parameter `bd.autoRunPackage` | Pass; `bdctl emulator avd create/update` round-trip, `list_avds` read-back, and hardware config preserved (tests) |
| 2026-11-19 | Fullscreen launch control removed | Emulator 37.2.13 rejects `-full-screen` and drops EWMH fullscreen when it resizes to the guest aspect ratio; arguments, AVD keys, and the runtime toggle were removed |
| 2026-11-19 | Legacy 1080x1920 + `hw.initialOrientation=landscape` AVD | Fixed; config migrated to 1920x1080 before spawn, emulator reports landscape |
| 2026-11-19 | `bdctl emulator run --avd bd-api29 --headless --gpu auto` | Pass; argv used `swangle`, boot completed, 1920x1080 screen, clean shutdown |
| 2026-11-19 | API 29 boot with `-gpu host` (headless) and `-gpu auto` (windowed) | Pass; boot completed and clean shutdown |
| 2026-11-19 | API 29 boot with `-gpu off` | Fail; `SIGSEGV` in render thread |
| 2026-11-19 | API 29 boot with `-gpu software`, `swiftshader`, `swiftshader_indirect`, `guest` | Fail; `SIGSEGV` during rendering |
| 2026-11-19 | API 29 boot with `-gpu swangle` (headless and windowed) | Pass; `sys.boot_completed=1`, 1080x1920 screenshot, XWayland window |
| 2026-11-19 | ADB property/package checks on booted API 29 | Pass; release 10, SDK 29, x86_64, `com.android.vending`, `com.google.android.gms` |
| 2026-11-19 | `bdctl emulator run` shutdown via `adb emu kill` | Pass; exit status 0, no new files in `/tmp/android-iz` |
| 2026-11-19 | `run-ui.sh` menu and saved-config quick run through a pty | Pass; booted, screenshot captured, menu returned, quit 0, UI temp removed |
| 2026-11-19 | `cargo fmt --check`, clippy, workspace tests | Pass |
| 2026-11-27 | Guest audio output on API 29 Play x86_64 | Pass; `hw.audioOutput=yes`, no `-no-audio`, windowed launch reaches PulseAudio |
| 2026-11-27 | Headless launch with `-qemu -display none` | Pass; boot completed, no PulseAudio init failure, `qemu-system-x86_64` sink input present |
| 2026-11-28 | Guest 440 Hz tone through `emulator play` scrcpy mode | Pass; isolated sink capture RMS 1198 with 440 Hz component; earlier RMS 7 result traced to kiosk lock blocking the tone app |
| 2026-11-28 | Guest 440 Hz tone through `emulator play` windowed mode | Pass; isolated sink capture RMS 1198 with 440 Hz component |
| 2026-11-28 | Play-time app freeze on API 29 | Pass; 30 unused packages disabled, Google Search/IME/launcher/YouTube/Gmail processes absent from `dumpsys meminfo`, GMS and Minecraft retained, game still resumed |
| 2026-11-28 | `bdctl emulator restore-apps --avd bd-api29` | Pass; disabled-package count dropped from 36 to 6 (remaining six are pre-existing image defaults), state persisted across reboot |
| 2026-11-28 | Play color and volume tuning on API 29 | Pass (color claim superseded 2026-12-05); guest brightness 255, music/system/notification volumes 15, host qemu sink input 150% and unmuted, `color-range=full`/`color-space=bt709` codec options accepted but ignored by the encoder, no launcher process while Minecraft resumed |
| 2026-12-05 | scrcpy color accuracy on API 29 | Pass; encoder emits BT.601 limited YUV with `video_signal_type_present_flag=0`; pinned scrcpy 3.3.4 (SDL2) renders the six primaries within 1/255 of `screencap`, scrcpy 5.0.1 (SDL3) renders green as 206/255 |

## Compatibility policy

1. A platform becomes "supported" only after a manual hardware test of the
   actual install and the intended workload.
2. An image becomes "supported" only after provenance, license, checksum,
   architecture, graphics, ADB boot, and Play/Minecraft behavior are documented.
3. The matrix must be updated with evidence, not optimism.
4. Missing acceleration, unsupported ABI, missing Play services, or failed
   certification must produce an actionable explanation in the UI.
