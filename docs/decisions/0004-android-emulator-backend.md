# 0004 - Official Android Emulator backend with Android 10 Play image

- Status: Accepted
- Date: 2026-11-19

## Context

Official Google system images target the Android Emulator's ranchu/goldfish
virtual hardware. Stock QEMU did not boot them in this project, and its contained
Alpine build exposes only `-display none`. Since the product targets a user's
own Play installation of Minecraft, the official Google Play image is the
relevant image family, and Google documents it for the Android Emulator.

A previous API 24 spike crashed during emulator startup, and an API 21 Google
APIs image was installed but never booted. Both were unsuitable and stale. The
project needed to re-test with the current stable emulator, a current Android
version, and a disposable project-local AVD.

## Decision

1. Use the official Android Emulator stable channel as the Android backend.
   The verified package is 37.2.13, build 16740729, downloaded from Google's
   stable repository after license acceptance, with size/SHA-1 verification and
   a project-local manifest.
2. Target Android 10 (API 29), tag `google_apis_playstore`, ABI `x86_64`,
   revision 9.0.0. Download it only from Google's official repository after
   showing the official license and requiring explicit acceptance. Do not bundle
   or redistribute it.
3. Keep every AVD, image, emulator, log, and temp file under the project home.
   Launch with private `HOME`, `ANDROID_*` homes, `TMPDIR`, `ANDROID_TMP`,
   `TEST_TMPDIR`, and a private ADB port. Never read or modify host Android
   Studio, SDK, AVD, or ADB state.
4. Expose the emulator's real renderer values (`auto`, `host`, `swangle`,
   `swiftshader`, `lavapipe`, `software`) and default to `auto`. Later boot
   evidence verified `host` headless, windowed `auto`, windowed `lavapipe`, and
   headless `swangle`; `off`, `software`, `swiftshader`, `swiftshader_indirect`,
   and `guest` had crashed with `SIGSEGV` in the earlier spike. Because
   emulator 37.2.13 crashes on headless `auto`, map headless `auto` to
   `swangle`. Keep `auto` as the windowed default; revisit the remaining modes
   only with real boot evidence.
5. Expose the backend through `bdctl emulator plan/install/status/avd/run` and
   through the `run-ui.sh` whiptail/dialog shell UI. The UI must display the
   official license before installation, default to the verified configuration,
   and run the emulator in a real desktop window after boot.
6. Remove the API 21 image/AVD and do not present the old QEMU-Android route as
   working. Keep contained QEMU for process/QMP diagnostics.
7. Stop at Play certification/Play Integrity and Minecraft delivery. Do not
   implement GApps sideloading, certification bypasses, or proprietary ARM
   translation.

## Consequences

- Android 10 boots with `sys.boot_completed=1`, SDK 29, x86_64, and the Play
  Store/GMS packages present; a real XWayland window and screenshots were
  verified.
- The product is currently Linux x86_64 + KVM only. Windows/macOS and ARM guests
  need separate tests and, for Apple Silicon, an arm64 image.
- Renderers are selectable. `host` and `lavapipe` provide hardware or software
  Vulkan paths, while `swangle`/`swiftshader` are software-backed and may be
  slow. No gaming-performance claim is made until Minecraft runs.
- Google sign-in, Play certification, Play delivery of Minecraft, and Minecraft
  execution remain unverified and are the next gating tests.
- Stock QEMU cannot be used as an alternative backend for official Google
  images without a different, reviewed image.

## Alternatives considered

- **Stock QEMU with official images**: rejected; the images target
  ranchu/goldfish hardware and no boot was demonstrated.
- **API 21 Google APIs image**: rejected as old, unverified, and not a Play
  target; removed.
- **API 24 local Play image spike**: rejected; it crashed and was not
  reproducible as a supported path.
- **Android-x86 or other third-party images**: deferred; each needs its own
  license, provenance, graphics, and Play/Minecraft review.
- **Tauri UI first**: rejected for this increment; the shell UI proves the
  configuration and launch path without adding an unverified GUI framework.
