# 0001 - CLI-first feasibility spike before the Tauri UI

- Status: Accepted
- Date: 2026-11-18

## Context

The product brief requires a Rust proof of concept before the polished launcher:
host detection, QEMU lifecycle, Android guest boot, ADB, and a usable graphics
path. The repository started empty. Building a Tauri shell and provisioning
workflow before those fundamentals were proven would encode unvalidated
assumptions and create a large surface with no testable Android path.

## Decision

1. Build a Cargo workspace with separated crates for platform, emulator types,
   QEMU, ADB, application diagnostics, and a CLI.
2. Ship `bdctl` as the first executable.
3. Defer Tauri, the frontend, input mapping, and storage until a reviewed
   Android image boots and renders under a chosen backend.
4. Permit CLI-only verified provisioning (contained QEMU, platform-tools,
   project images, official system images) because containment and license
   gates are prerequisites for an Android test. This is not the deferred
   end-user provisioning UI.
5. Use the CLI to produce evidence for the compatibility matrix.

## Consequences

- The first deliverable is testable on a headless host.
- There is no end-user GUI yet.
- The eventual UI can call the same application-core functions through Tauri
  commands instead of duplicating logic in TypeScript.
- The emulator backend trait is deferred until the Android backend choice is
  understood; the `emulator-api` crate currently holds neutral types only.

## Alternatives considered

- **Tauri first**: rejected because it would not answer the blocking Android
  image, graphics, and Play questions.
- **Single crate**: rejected because platform, QEMU, and ADB concerns need
  independent testing and future replacement.
