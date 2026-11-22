# Security and privacy model

## Scope

This document covers the current feasibility CLI, the official Android Emulator
backend, and the `run-ui.sh` shell frontend, plus the intended security
boundaries for the future desktop application. It is not a claim that the
unimplemented layers are secure; it records what exists and what must be built
before those layers can ship.

## Assets to protect

- The user's Google account, password, session cookies, and OAuth/refresh
  tokens. BedrockDroid must never possess these.
- The user's Minecraft entitlement and Play purchase state.
- Android guest data, including worlds, screenshots, and account state inside
  the guest.
- Host files outside the selected device and user-approved folders.
- Downloaded images and tools, which are untrusted until verified.
- Diagnostic logs, which may contain device identifiers or paths.

## Trust boundaries

```text
untrusted network
      |
      v
download metadata / artifacts  --(verify hash/signature)--> local component
      |
      v
host process (QEMU, Android Emulator, ADB)  --(local QMP / ADB)--> guest
      |
      v
Android guest  --(official UI)--> Google services
      |
      v
user files / worlds
```

The Android guest and anything installed inside it are outside BedrockDroid's
trust boundary. The guest may be compromised. File import/export must treat
guest data as untrusted input.

## Current controls

### Project home and isolation

- Every mutable artifact lives under one project home (default
  `./.bedrockdroid`). The home is rejected if it falls inside a known Android
  SDK, AVD, or Android Studio directory.
- `Home::ensure_layout` creates `0700` directories and verifies that no layout
  path escapes the project home through a symlink.
- Android-related environment variables and known SDK/AVD/Studio locations are
  reported as ignored. They are never selected as the runtime, image, or import
  source, and imports from them are refused.
- The ADB server port is derived from the project home in the unprivileged
  range (20,000-29,999) and is never 5037. Overrides are rejected if privileged
  or equal to 5037.
- ADB children receive project-local `HOME`, `ANDROID_USER_HOME`, and `TMPDIR`,
  plus the private `ANDROID_ADB_SERVER_PORT`. QEMU removes Android SDK/AVD
  environment variables before launch.
- The Android Emulator receives project-local `HOME`, `ANDROID_USER_HOME`,
  `ANDROID_AVD_HOME`, `ANDROID_EMULATOR_HOME`, `ANDROID_SDK_ROOT`, `TMPDIR`,
  `ANDROID_TMP`, `TEST_TMPDIR`, and the private ADB port. It does not read or
  modify host `~/.android` AVDs, a host SDK, or a system emulator.

### Process execution

- QEMU is started with `tokio::process::Command` and an argv vector. There is no
  `sh -c`, string concatenation, or shell interpolation.
- QEMU is the project-contained Alpine musl runtime, invoked through its
  bundled loader with an explicit library path, `-L <project data dir>`, and
  `-no-user-config`. System QEMU is never selected. Android SDK/AVD
  environment variables are removed from the child, and only the required
  module path is added.
- Disk paths are passed inside `-blockdev` JSON, avoiding comma-separated option
  parsing issues. Non-UTF-8 paths are rejected rather than silently mangled.
- The child has `kill_on_drop(true)`, and shutdown escalates from QMP `quit` to
  `start_kill` after a bounded grace period.
- The Android Emulator is the project-contained official binary, launched with
  an argv vector. AVD names, image tags, ABIs, memory, vCPU, display, and disk
  values are validated before they are written to `config.ini`.
- Emulator stdout/stderr go to files under the project `runs/` directory.
  Shutdown uses serial-targeted `adb emu kill` and then a bounded child kill.
- Emulator crash data is directed to `.bedrockdroid/tmp/android` through
  `ANDROID_TMP`/`TEST_TMPDIR`; a verified launch produced no new files under
  the host's `/tmp/android-*` directory.
- The application does not request elevated privileges.

### QMP

- On Unix, QMP uses a per-run Unix socket inside a `0700` directory. The socket
  is local-only and is removed after the run.
- On Windows, QMP uses a loopback TCP port. Windows has no equivalent Unix-domain
  socket path in this implementation. The port is chosen by binding
  `127.0.0.1:0`; the race between releasing the listener and QEMU binding is
  accepted for the PoC and must be revisited for production.
- QMP messages are validated as JSON and command responses are matched by ID.
- QMP is not exposed on a public interface.
- QMP grants full VM control. A production design should consider per-user ACLs
  and a token/pipe mechanism on Windows.

### ADB

- ADB is the project-contained official platform-tools binary, not a system
  ADB.
- The ADB server runs on a project-derived private port with private `HOME`,
  `ANDROID_USER_HOME`, and `TMPDIR`. It does not attach to the shared server on
  port 5037; the pre-existing host server remains untouched. The Android
  Emulator is launched on the same private port.
- Every device-targeted operation requires an explicit serial and passes it via
  `-s`.
- Serials are rejected if empty, whitespace-containing, or starting with `-`.
- ADB commands are argv arrays, not shell strings.
- Commands have timeouts and the child is killed on drop.
- `wait_for_boot` checks device state before reading properties.
- The app does not enable ADB over a public network interface or run
  `adb root`.

### Logs

- Logs go to stderr; JSON diagnostics go to stdout so they can be separated.
- Current diagnostics include paths, VM/AVD names, accelerator lists, device
  serials, and QEMU/emulator/ADB errors. The QEMU argument vector is returned in
  the JSON run summary. This is appropriate for local developer diagnostics but
  must be redacted before inclusion in a support bundle. Emulator logs and
  crash databases remain under `.bedrockdroid/runs` and `.bedrockdroid/tmp`.
- No credentials or Play tokens exist in the current code.
- Future support bundles must redact account identifiers, serials, and host
  paths as needed.

### Files

- The run directory is created under the project home's `runs/` directory. On
  Unix it is `0700`; log files are `0600`.
- VM, image, and run-directory names are restricted to ASCII alphanumerics,
  `.`, `_`, and `-`, preventing path traversal through the name.
- Image paths are resolved and canonicalized inside the project `images/`
  directory, including for `vm smoke`.
- Disk images must exist and be regular files before QEMU is started.
- `--force` replacement and cleanup use the guarded tree-removal helper, which
  refuses paths outside the project home. The current code does not read,
  modify, export, or delete Android SDK/AVD files or arbitrary user files
  outside the project home.
- Project AVDs live under `.bedrockdroid/avd`. Recreating an AVD with `--force`
  affects only that project-local directory; the UI asks for confirmation
  before recreating a saved AVD.
- `run-ui.sh` writes `.bedrockdroid/run-ui.conf` under `umask 077` and keeps
  temporary license/status files in `.bedrockdroid/tmp/run-ui.*`, removing them
  on exit. It does not write to `/tmp`.

### Downloads and provisioning

- All downloads use HTTPS through the Rust `ureq` client with normal certificate
  validation. Artifact sources are limited to official Alpine and Google
  repositories used by the implemented components; there is no arbitrary URL
  installer.
- Platform-tools, the Android Emulator, and Android system images are verified
  against the size and SHA-1 published in Google's official repository XML
  before they are marked installed. Archives are extracted into a staging
  directory and renamed into place only after verification.
- ZIP extraction rejects absolute paths, parent traversal, and symlink entries;
  extraction staging stays under the project `downloads/` directory.
- Downloads write to `.part` files, resume with HTTP `Range` when the server
  supports it, retry transport failures, and discard a partial file on a hash
  mismatch. A partial file is never treated as an installed component.
- The official Android SDK license is printed and must be accepted with
  `--accept-license` before platform-tools, the Android Emulator, or a system
  image is downloaded.
- The emulator install records the stable channel, build ID, source URL,
  archive size, SHA-1, and installation time in
  `sdk/emulator/provision.json`.
- Alpine QEMU packages are installed with `apk` signature verification against
  the signing keys referenced by Alpine's APKINDEX. The `apk.static` bootstrap
  and repository metadata are fetched over HTTPS with a size check; their trust
  root is TLS and the fetched Alpine keys, not an independent pinned key in
  this repository.
- The contained QEMU version is probed after installation, and a manifest
  records its program, version, source, and module/data directories.
- Installed Android images carry a manifest with API, tag, ABI, revision,
  source URL, SHA-1, license ID, backend, and installation time.
- No Google account credentials, cookies, refresh tokens, GApps bundle, or
  Minecraft APK are downloaded or stored.

## Threats and mitigations

| Threat | Current mitigation | Remaining work |
| --- | --- | --- |
| Shell injection through paths or names | argv-only execution; name validation; blockdev JSON | Review all future command construction |
| Malicious QMP client on host | Local socket in `0700` run directory; loopback on Windows | Harden Windows transport; consider ACLs |
| Unauthorized ADB target | Private server port and homes; explicit serial + `-s`; no global shell commands | Device allowlist and per-instance serial tracking |
| Path traversal | Name whitelist; image/import containment; guarded tree removal | Continue canonicalizing every future import/export path |
| Malicious downloaded image | HTTPS; official repository size/SHA-1; staging and post-verification rename; license gate | Pin repository metadata/signing roots and add independent checksum review |
| Malicious QEMU bootstrap | HTTPS; Alpine apk signature verification; post-install version probe | Pin Alpine keys and verify APKINDEX signatures independently of TLS |
| Guest compromise affecting host | QEMU runs unprivileged; no shared folders yet | Add CSP/portal, least-privilege file broker, no host mounts |
| Credential capture | No Google credential UI in scope | Keep official Google UI; never log or proxy tokens |
| Play Integrity bypass pressure | Explicit non-goal | Stop at the blocker; document lawful alternatives |
| Log leakage | No credentials present | Redaction and support-bundle review |
| Local resource exhaustion | Memory/vCPU validation; timeouts; downloads confined to the project home | Disk quotas, concurrent-VM limits, cancellation |
| Stale/rogue QEMU binary | Project-contained manifest and Alpine package verification; system QEMU ignored | Pin bootstrap trust and re-verify at launch |
| Rogue Android Emulator or SDK | Official stable-channel download, size/SHA-1 verification, manifest, project-contained extraction; host emulator/SDK ignored | Pin repository metadata and re-verify before launch |
| Host AVD contamination | Private `ANDROID_AVD_HOME`/`ANDROID_EMULATOR_HOME`; only project-local AVDs listed or modified | Add clearer provenance display and AVD ownership checks |
| UI temp/license leakage | Temp files under `0700` project home; cleanup on exit; no `/tmp` writes | Add explicit log redaction and retention policy |
| Emulator crash data leaking host paths | `ANDROID_TMP`/`TEST_TMPDIR` under the project home; crash DB stays local | Document crash-report review before sharing |

## Privacy

- No telemetry or analytics is implemented.
- The CLI makes network requests only when the user runs a provisioning,
  catalog, or install command. Destinations are the official Alpine and Google
  download hosts listed in the source (QEMU, platform-tools, Android Emulator,
  and system images).
- Future telemetry must be opt-in and default off.
- The application must not collect Google credentials, Play purchase tokens, or
  account identifiers.
- Guest data remains local unless the user explicitly exports it.

## Destructive actions

The current code can replace project-local runtime components, installed system
images, and project-local AVDs when `--force` is passed. It does not delete
devices, worlds, or arbitrary user files, and the shell UI confirms AVD
recreation. Future agents must:

- Require explicit user confirmation before deleting a VM/AVD or overwriting
  data.
- Back up before modifying worlds.
- Use atomic writes and verify archives.
- Never treat an imported archive as trusted or extract it outside a confined
  directory.
- Keep deletion constrained to canonical paths under the project home.

## Incident reporting

If a security issue is found, record it in the repository issue tracker (when
available) with:

- affected version/commit,
- reproduction steps,
- whether credentials or guest data were exposed,
- mitigation and follow-up test.

Do not include real Google credentials or another person's data in a report.
