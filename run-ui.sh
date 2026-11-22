#!/usr/bin/env bash
# BedrockDroid launcher.
#
# On a desktop session this builds and opens the native launcher window
# (`bdgui`): a project-local Android Emulator AVD manager with play, edit, and
# delete actions. Without a display, or with BEDROCKDROID_SHELL_UI=1, it falls
# back to the whiptail/dialog menu below.
#
# Every mutable path, download, temporary file, and AVD stays under
# BEDROCKDROID_HOME (default: ./.bedrockdroid). Existing Android Studio, SDK,
# AVD, and ADB installations are never selected or modified.

set -u -o pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
HOME_DIR="${BEDROCKDROID_HOME:-$ROOT_DIR/.bedrockdroid}"
BDCTL="$ROOT_DIR/target/release/bdctl"
BDGUI="$ROOT_DIR/target/release/bdgui"
CONFIG_FILE="$HOME_DIR/run-ui.conf"
UI_TMP=""

# Defaults. Android 10 is API 29; the Google Play image is official and
# emulator-only. Auto lets the emulator use the host GPU when it is stable.
AVD_NAME="bd-api29"
API="29"
TAG="google-play"
ABI="x86_64"
MEMORY="2048"
CPUS="2"
WIDTH="1080"
HEIGHT="1920"
DENSITY="240"
DISK_GIB="6"
GPU="auto"
ORIENTATION="portrait"
WINDOW="1"
# Play always starts Minecraft; the native GUI exposes an "Open Android
# emulator" menu for the home screen instead of a per-installation field.
AUTO_RUN="com.mojang.minecraftpe"
RECREATE="0"

# Desktop sessions get the native launcher window. Set
# BEDROCKDROID_SHELL_UI=1 to force the whiptail/dialog fallback, for example
# over SSH without a display.
build_and_run_gui() {
    command -v cargo >/dev/null 2>&1 || {
        printf 'error: cargo is not installed; install Rust and retry.\n' >&2
        exit 1
    }
    local build=0
    if [ ! -x "$BDGUI" ]; then
        build=1
    elif [ -n "$(find "$ROOT_DIR/app" -name '*.rs' -newer "$BDGUI" -print -quit 2>/dev/null)" ]; then
        build=1
    elif [ "$ROOT_DIR/Cargo.toml" -nt "$BDGUI" ]; then
        build=1
    fi
    if [ "$build" = 1 ]; then
        printf 'Building bdgui (release)...\n'
        ( cd "$ROOT_DIR" && cargo build --release -p bdgui ) || {
            printf 'error: cargo build failed. Run "cargo build --release -p bdgui" in %s and retry.\n' "$ROOT_DIR" >&2
            exit 1
        }
    fi
    exec "$BDGUI" --home "$HOME_DIR"
}

if [ -z "${BEDROCKDROID_SHELL_UI:-}" ] &&
    { [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; }; then
    build_and_run_gui
fi

if command -v whiptail >/dev/null 2>&1; then
    UI="whiptail"
elif command -v dialog >/dev/null 2>&1; then
    UI="dialog"
else
    printf 'error: this UI needs whiptail or dialog (install newt or dialog)\n' >&2
    exit 1
fi

cleanup() {
    if [ -n "$UI_TMP" ] && [ -d "$UI_TMP" ]; then
        rm -rf -- "$UI_TMP"
    fi
}
trap cleanup EXIT

install -d -m 700 "$HOME_DIR" "$HOME_DIR/tmp"
UI_TMP="$(mktemp -d "$HOME_DIR/tmp/run-ui.XXXXXX")"

ui() {
    "$UI" --title "BedrockDroid" "$@"
}

msg() {
    ui --msgbox "$1" "${2:-14}" "${3:-82}"
}

yesno() {
    local default=""
    if [ "${2:-yes}" = "no" ]; then
        default="--defaultno"
    fi
    # shellcheck disable=SC2086
    ui $default --yesno "$1" "${3:-16}" "${4:-82}"
}

inputbox() {
    local text="$1" default="${2:-}"
    ui --inputbox "$text" 10 82 "$default" 3>&1 1>&2 2>&3
}

pick() {
    local text="$1"
    shift
    ui --menu "$text" 22 82 12 "$@" 3>&1 1>&2 2>&3
}

textbox() {
    ui --scrolltext --textbox "$2" "${3:-30}" "${4:-100}"
}

show_error() {
    msg "Error\n\n$1" 18 82
}

die() {
    show_error "$1"
    exit 1
}

bdctl() {
    "$BDCTL" --home "$HOME_DIR" "$@"
}

build_bdctl() {
    command -v cargo >/dev/null 2>&1 || die "cargo is not installed; install Rust and retry."
    local build=0
    if [ ! -x "$BDCTL" ]; then
        build=1
    elif [ -n "$(find "$ROOT_DIR/app" -name '*.rs' -newer "$BDCTL" -print -quit 2>/dev/null)" ]; then
        build=1
    elif [ "$ROOT_DIR/Cargo.toml" -nt "$BDCTL" ]; then
        build=1
    fi
    if [ "$build" = 0 ]; then
        return 0
    fi
    printf 'Building bdctl (release)...\n'
    ( cd "$ROOT_DIR" && cargo build --release -p bdctl ) || die "cargo build failed. Run 'cargo build --release -p bdctl' in $ROOT_DIR and retry."
}

load_config() {
    [ -f "$CONFIG_FILE" ] || return 0
    local key value
    while IFS='=' read -r key value; do
        case "$key" in
            AVD_NAME) [ -n "$value" ] && AVD_NAME="$value" ;;
            API) [ -n "$value" ] && API="$value" ;;
            TAG) [ -n "$value" ] && TAG="$value" ;;
            ABI) [ -n "$value" ] && ABI="$value" ;;
            MEMORY) [ -n "$value" ] && MEMORY="$value" ;;
            CPUS) [ -n "$value" ] && CPUS="$value" ;;
            WIDTH) [ -n "$value" ] && WIDTH="$value" ;;
            HEIGHT) [ -n "$value" ] && HEIGHT="$value" ;;
            DENSITY) [ -n "$value" ] && DENSITY="$value" ;;
            DISK_GIB) [ -n "$value" ] && DISK_GIB="$value" ;;
            GPU) [ -n "$value" ] && GPU="$value" ;;
            ORIENTATION) [ -n "$value" ] && ORIENTATION="$value" ;;
            WINDOW) [ -n "$value" ] && WINDOW="$value" ;;
            AUTO_RUN) [ -n "$value" ] && AUTO_RUN="$value" ;;
        esac
    done < "$CONFIG_FILE"
}

save_config() {
    umask 077
    {
        printf 'AVD_NAME=%s\n' "$AVD_NAME"
        printf 'API=%s\n' "$API"
        printf 'TAG=%s\n' "$TAG"
        printf 'ABI=%s\n' "$ABI"
        printf 'MEMORY=%s\n' "$MEMORY"
        printf 'CPUS=%s\n' "$CPUS"
        printf 'WIDTH=%s\n' "$WIDTH"
        printf 'HEIGHT=%s\n' "$HEIGHT"
        printf 'DENSITY=%s\n' "$DENSITY"
        printf 'DISK_GIB=%s\n' "$DISK_GIB"
        printf 'GPU=%s\n' "$GPU"
        printf 'ORIENTATION=%s\n' "$ORIENTATION"
        printf 'WINDOW=%s\n' "$WINDOW"
        printf 'AUTO_RUN=%s\n' "$AUTO_RUN"
    } > "$CONFIG_FILE"
}

tag_dir() {
    case "$TAG" in
        google-play) printf 'google_apis_playstore' ;;
        google-apis) printf 'google_apis' ;;
        *) printf '' ;;
    esac
}

tag_label() {
    case "$TAG" in
        google-play) printf 'Google Play' ;;
        google-apis) printf 'Google APIs' ;;
        *) printf '%s' "$TAG" ;;
    esac
}

gpu_label() {
    case "$GPU" in
        auto) printf 'Auto (recommended)' ;;
        host) printf 'Host GPU (OpenGL / Vulkan)' ;;
        swangle) printf 'ANGLE + SwiftShader' ;;
        swiftshader) printf 'SwiftShader' ;;
        lavapipe) printf 'Lavapipe (Vulkan)' ;;
        software) printf 'Software' ;;
        *) printf '%s' "$GPU" ;;
    esac
}

show_license_file() {
    local title="$1" file="$2"
    textbox "$title" "$file" 32 104
}

write_license() {
    local output="$1"
    shift
    local error_file="$UI_TMP/license.err"
    if ! bdctl "$@" > "$output" 2> "$error_file"; then
        {
            printf 'Could not retrieve the official license.\n\n'
            cat "$error_file"
        } > "$output.error"
        show_license_file "License retrieval failed" "$output.error"
        return 1
    fi
}

ensure_adb() {
    if [ -x "$HOME_DIR/runtime/platform-tools/adb" ]; then
        return 0
    fi
    local license="$UI_TMP/platform-tools-license.txt"
    write_license "$license" runtime provision adb --print-license || return 1
    show_license_file "Android SDK License - Platform-Tools" "$license" || return 1
    if yesno "Accept the official Android SDK License Agreement for platform-tools?\n\nThis downloads Google platform-tools into the project runtime:\n$HOME_DIR/runtime/platform-tools" yes 18 82; then
        clear
        bdctl runtime provision adb --accept-license || { show_error "Platform-tools installation failed. See terminal output."; return 1; }
        return 0
    fi
    msg "Platform-tools were not installed and the license was not accepted." 12 82
    return 1
}

ensure_emulator() {
    if [ -x "$HOME_DIR/sdk/emulator/emulator" ] && [ -f "$HOME_DIR/sdk/emulator/provision.json" ]; then
        return 0
    fi
    local license="$UI_TMP/emulator-license.txt"
    write_license "$license" emulator install --print-license || return 1
    show_license_file "Android SDK License - Android Emulator" "$license" || return 1
    if yesno "Accept the official Android SDK License Agreement for the Android Emulator?\n\nThis downloads the stable Google emulator into:\n$HOME_DIR/sdk/emulator" yes 18 82; then
        local force=()
        if [ -e "$HOME_DIR/sdk/emulator" ]; then
            force=(--force)
        fi
        clear
        bdctl emulator install --accept-license "${force[@]}" || { show_error "Android Emulator installation failed. See terminal output."; return 1; }
        return 0
    fi
    msg "The Android Emulator was not installed and the license was not accepted." 12 82
    return 1
}

ensure_image() {
    local tag_path
    tag_path="$(tag_dir)"
    [ -n "$tag_path" ] || die "Unknown image tag: $TAG"
    if [ -f "$HOME_DIR/sdk/system-images/android-$API/$tag_path/$ABI/provision.json" ]; then
        return 0
    fi
    local license="$UI_TMP/image-license.txt"
    write_license "$license" android install --api "$API" --tag "$TAG" --abi "$ABI" --print-license || return 1
    show_license_file "Android System Image License - API $API $(tag_label)" "$license" || return 1
    if yesno "Accept the official system image license and download Android API $API ($(tag_label), $ABI)?\n\nImage path:\n$HOME_DIR/sdk/system-images/android-$API/$tag_path/$ABI" yes 18 82; then
        clear
        bdctl android install --api "$API" --tag "$TAG" --abi "$ABI" --accept-license || { show_error "Android system image installation failed. See terminal output."; return 1; }
        return 0
    fi
    msg "The system image was not installed and the license was not accepted." 12 82
    return 1
}

ensure_components() {
    ensure_adb || return 1
    ensure_emulator || return 1
    ensure_image || return 1
}

configure_tag() {
    local choice
    choice="$(ui --default-item "$TAG" --menu "Choose the official Google system image tag.\n\nGoogle Play images include the Play Store and are intended for the Android Emulator. Google APIs images do not include the Play Store." 20 84 4 \
        "google-play" "Google Play (official, includes Play Store)" \
        "google-apis" "Google APIs (official, no Play Store)" 3>&1 1>&2 2>&3)" || return 1
    TAG="$choice"
}

configure_resolution() {
    local choice
    choice="$(ui --default-item "$WIDTHx$HEIGHT" --menu "Choose the emulated display resolution." 20 82 6 \
        "720x1280" "720 x 1280 (lightest)" \
        "1080x1920" "1080 x 1920 (verified default)" \
        "1440x2560" "1440 x 2560 (large window)" 3>&1 1>&2 2>&3)" || return 1
    WIDTH="${choice%x*}"
    HEIGHT="${choice#*x}"
}

configure() {
    local value choice

    value="$(inputbox "Project-local AVD name (letters, digits, '.', '_', '-')." "$AVD_NAME")" || return 1
    [ -n "$value" ] && AVD_NAME="$value"

    value="$(inputbox "Android API level. Android 10 is API 29. Only images installed or installable from Google's official repository are accepted." "$API")" || return 1
    [ -n "$value" ] && API="$value"

    configure_tag || return 1

    choice="$(pick "Choose the guest ABI.\n\nx86_64 is the only ABI verified with this host and emulator." \
        "x86_64" "x86_64 (verified)")" || return 1
    ABI="$choice"

    choice="$(ui --default-item "$MEMORY" --menu "Choose guest RAM in MiB." 18 70 6 \
        "2048" "2048 MiB (verified default)" \
        "4096" "4096 MiB" \
        "6144" "6144 MiB" \
        "8192" "8192 MiB" 3>&1 1>&2 2>&3)" || return 1
    MEMORY="$choice"

    choice="$(ui --default-item "$CPUS" --menu "Choose guest vCPUs." 18 70 6 \
        "2" "2 vCPUs (verified default)" \
        "4" "4 vCPUs" \
        "6" "6 vCPUs" \
        "8" "8 vCPUs" 3>&1 1>&2 2>&3)" || return 1
    CPUS="$choice"

    configure_resolution || return 1

    choice="$(ui --default-item "$GPU" --menu "Choose the emulator graphics renderer.\n\nAuto normally uses the host GPU. Host forces host OpenGL/Vulkan. The other modes are software fallbacks." 20 84 8 \
        "auto" "Auto (recommended)" \
        "host" "Host GPU (OpenGL / Vulkan)" \
        "swangle" "ANGLE + SwiftShader" \
        "swiftshader" "SwiftShader" \
        "lavapipe" "Lavapipe (Vulkan)" \
        "software" "Software (slowest)" 3>&1 1>&2 2>&3)" || return 1
    GPU="$choice"

    choice="$(ui --default-item "$ORIENTATION" --menu "Choose the initial Android orientation.\n\nLandscape writes a wide AVD panel so the emulator keeps it after boot; the launcher also locks the guest orientation." 18 82 2 \
        "portrait" "Portrait" \
        "landscape" "Landscape" 3>&1 1>&2 2>&3)" || return 1
    ORIENTATION="$choice"

    choice="$(ui --default-item "$DISK_GIB" --menu "Choose the data partition size." 18 70 5 \
        "4" "4 GiB" \
        "6" "6 GiB (default for Play images)" \
        "8" "8 GiB" \
        "16" "16 GiB" 3>&1 1>&2 2>&3)" || return 1
    DISK_GIB="$choice"

    if yesno "Show the emulator window?\n\nChoose No only for a headless boot that you will inspect with 'bdctl adb'." yes 14 82; then
        WINDOW="1"
    else
        WINDOW="0"
    fi

    if [ -f "$HOME_DIR/avd/$AVD_NAME.ini" ]; then
        if yesno "The AVD '$AVD_NAME' already exists in the project home.\n\nRecreate it with the new settings? This deletes its project-local data, not any user AVD outside $HOME_DIR/avd." no 18 84; then
            RECREATE="1"
        else
            RECREATE="0"
        fi
    else
        RECREATE="1"
    fi

    local window_label="windowed"
    [ "$WINDOW" = "0" ] && window_label="headless"

    local autostart_label="home screen"
    [ -n "$AUTO_RUN" ] && autostart_label="$AUTO_RUN"

    local summary
    summary="Create and run this AVD?\n\nName:       $AVD_NAME\nAndroid:    API $API ($(tag_label))\nABI:        $ABI\nRAM:        $MEMORY MiB\nvCPUs:      $CPUS\nDisplay:    $WIDTH x $HEIGHT @ $DENSITY dpi\nData:       $DISK_GIB GiB\nGPU:        $(gpu_label)\nRotation:   $ORIENTATION\nAuto-run:   $autostart_label\nMode:       $window_label\n\nHome:       $HOME_DIR"
    yesno "$summary" yes 30 88 || return 1

    save_config
}

run_emulator() {
    if [ "$RECREATE" = "1" ] || [ ! -f "$HOME_DIR/avd/$AVD_NAME.ini" ]; then
        local create_args=(emulator avd create \
            --name "$AVD_NAME" --api "$API" --tag "$TAG" --abi "$ABI" \
            --memory-mib "$MEMORY" --cpus "$CPUS" \
            --width "$WIDTH" --height "$HEIGHT" --density "$DENSITY" \
            --disk-gib "$DISK_GIB" --gpu "$GPU" --orientation "$ORIENTATION" \
            --auto-run "$AUTO_RUN")
        if [ "$RECREATE" = "1" ]; then
            create_args+=(--force)
        fi
        bdctl "${create_args[@]}" || { show_error "AVD creation failed. See terminal output."; return 1; }
    fi

    # Apply the per-AVD launch parameters even when the AVD was kept, so the
    # auto-run package always matches this configuration.
    bdctl emulator avd update --name "$AVD_NAME" --auto-run "$AUTO_RUN" >/dev/null \
        || { show_error "Could not save the launch parameters."; return 1; }

    local run_args=(emulator run --avd "$AVD_NAME" --gpu "$GPU" --boot-timeout-secs 300)
    if [ "$WINDOW" = "0" ]; then
        run_args+=(--headless)
    fi

    clear
    printf 'Starting BedrockDroid\n'
    printf '  AVD:     %s\n' "$AVD_NAME"
    printf '  Android: API %s (%s)\n' "$API" "$(tag_label)"
    printf '  GPU:     %s\n' "$(gpu_label)"
    printf '  Rotation:%s\n' " $ORIENTATION"
    if [ -n "$AUTO_RUN" ]; then
        printf '  Auto-run:%s\n' " $AUTO_RUN"
    fi
    printf '  Home:    %s\n\n' "$HOME_DIR"
    printf 'The emulator window opens after boot. Close it or press Ctrl-C to shut down.\n\n'

    bdctl "${run_args[@]}"
    local status=$?
    if [ "$status" -ne 0 ]; then
        show_error "The emulator exited with status $status.\n\nInspect the logs under:\n$HOME_DIR/runs"
        return 1
    fi
    RECREATE="0"
    return 0
}

show_status() {
    local file="$UI_TMP/status.txt"
    {
        printf '=== Android Emulator ===\n'
        bdctl emulator status
        printf '\n=== Installed Android images ===\n'
        bdctl android installed
        printf '\n=== Runtime ===\n'
        bdctl runtime status
    } > "$file" 2>&1 || true
    textbox "BedrockDroid status" "$file" 32 104
}

show_licenses() {
    local choice file
    choice="$(pick "View an official license. Viewing does not install anything." \
        "adb" "Android SDK License - Platform-Tools" \
        "emulator" "Android SDK License - Android Emulator" \
        "image" "Android System Image License - current configuration")" || return 1
    case "$choice" in
        adb)
            file="$UI_TMP/platform-tools-license.txt"
            write_license "$file" runtime provision adb --print-license || return 0
            show_license_file "Android SDK License - Platform-Tools" "$file"
            ;;
        emulator)
            file="$UI_TMP/emulator-license.txt"
            write_license "$file" emulator install --print-license || return 0
            show_license_file "Android SDK License - Android Emulator" "$file"
            ;;
        image)
            file="$UI_TMP/image-license.txt"
            write_license "$file" android install --api "$API" --tag "$TAG" --abi "$ABI" --print-license || return 0
            show_license_file "Android System Image License - API $API $(tag_label)" "$file"
            ;;
    esac
}

main_menu() {
    load_config
    while :; do
        local choice
        choice="$(ui --default-item "run" --menu "Android 10 (API 29) with the official Google Play image.\nAll downloads and AVDs stay under:\n$HOME_DIR" 20 84 8 \
            "run" "Configure and run the emulator" \
            "quick" "Run the saved configuration" \
            "status" "Show installed components and AVDs" \
            "licenses" "View official licenses" \
            "quit" "Exit" 3>&1 1>&2 2>&3)" || break
        case "$choice" in
            run)
                if configure; then
                    ensure_components || continue
                    run_emulator || continue
                fi
                ;;
            quick)
                load_config
                RECREATE="0"
                ensure_components || continue
                run_emulator || continue
                ;;
            status) show_status ;;
            licenses) show_licenses ;;
            quit|"") break ;;
        esac
    done
}

build_bdctl
main_menu
