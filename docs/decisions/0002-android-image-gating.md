# 0002 - No Play image redistribution; Android backend choice remains open

- Status: Accepted in part; backend/image choice resolved by
  [0004](0004-android-emulator-backend.md). The no-redistribution and
  official-download rules remain in force.
- Date: 2026-11-18

## Context

The initial plan treats QEMU as the first backend and Google Play as a gated
capability. Feasibility work found two distinct risks:

1. **Licensing.** Google Play system images are Android SDK components. The
   Android SDK terms restrict redistribution of the SDK and its parts. The
   project cannot bundle or redistribute such an image without explicit rights.
   Whether a Play image may be used outside the official Android Emulator also
   requires review.
2. **Virtual hardware.** The locally installed SDK image targets the Android
   Emulator's ranchu/goldfish hardware. Stock QEMU boot of that image has not
   been demonstrated. The Android Emulator itself crashed on the development
   host before ADB attached at the time, so even the emulator route was
   unverified then; ADR 0004 records the later verified path.

Google Play certification and Play Integrity may also reject virtual devices.
Bypassing any of these controls is a product non-goal.

The feasibility CLI now catalogs and installs these official images from Google's
repositories into the user's project home after an explicit license gate. That
implements user-directed acquisition and provenance recording; it does not grant
redistribution rights or prove that the images boot outside the Android
Emulator.

## Decision

1. Do not bundle or redistribute Google Play/GMS images, GApps bundles,
   proprietary ARM translation libraries, or Minecraft APKs. Official Google
   system images may only be downloaded from Google's repositories into the
   user's project home, on explicit user request, after printing the official
   license and requiring acceptance.
2. Record the source URL, size, SHA-1, revision, license ID, and
   `backend: android-emulator` in the installed-image manifest. Do not relabel
   these images as stock-QEMU compatible.
3. Do not claim stock QEMU can boot an Android SDK image until it is executed and
   documented.
4. Do not implement Google Play sign-in in BedrockDroid. Any future flow must use
   the official Android UI inside a compliant guest.
5. Shortlist independently distributable Android images and review each image's
   license, provenance, architecture, graphics support, and stock-QEMU
   compatibility.
6. If no compliant stock-QEMU image exists, write a follow-up ADR selecting:
   - a different reviewed image built for stock QEMU,
   - an Android Emulator backend,
   - or another lawful virtual-device backend.
7. Keep `emulator-api` backend-neutral so this decision does not leak into the
   rest of the application.

## Consequences

- Official image acquisition and verification are feasible: the catalog reads
  Google's repository XML, and installation enforces the license, size, and
  SHA-1 gates. The project now carries an API 29 Google Play image installed
  this way; the old API 21 image was removed.
- The backend choice was resolved in ADR 0004: the project uses the official
  Android Emulator, and the API 29 Play image booted with ADB, a window, and the
  Play/GMS packages. Stock QEMU remains unsupported for these images.
- The product may have to launch with a non-Play Android guest and explain the
  limitation, or support only configurations Google actually permits.
- The application must surface certification/compatibility failures honestly.
- Provisioning must never use invented URLs or checksums and must preserve the
  `android-emulator` backend marker on official images.

## Alternatives rejected

- **Ship a Play SDK image with the app**: redistribution and intended-use
  questions are unresolved; rejected.
- **Use unofficial GApps**: violates non-goals and creates security and
  certification problems; rejected.
- **Bypass Play Integrity/certification**: prohibited; rejected.
- **Assume the Android Emulator is just QEMU**: contradicted by the ranchu
  artifacts and the emulator's custom device/graphics stack; rejected.
