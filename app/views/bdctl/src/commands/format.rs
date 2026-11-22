//! Shared output formatting for CLI views.

use platform::VirtualizationStatus;

pub(crate) fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut unit = 1usize;
    let mut divisor = 1024u128;
    while u128::from(bytes) >= divisor * 1024 && unit < UNITS.len() - 1 {
        divisor *= 1024;
        unit += 1;
    }
    let scaled = (u128::from(bytes) * 100) / divisor;
    format!("{}.{:02} {}", scaled / 100, scaled % 100, UNITS[unit])
}

pub(crate) fn print_adb_info(info: &android_adb::AndroidDeviceInfo) {
    println!("Serial: {}", info.serial);
    println!("Boot completed: {}", info.boot_completed);
    println!(
        "Boot animation: {}",
        info.bootanim.as_deref().unwrap_or("unknown")
    );
    println!("Android SDK: {}", info.sdk.as_deref().unwrap_or("unknown"));
    println!(
        "Android release: {}",
        info.release.as_deref().unwrap_or("unknown")
    );
    println!("ABI: {}", info.abi.as_deref().unwrap_or("unknown"));
    println!("Model: {}", info.model.as_deref().unwrap_or("unknown"));
}

pub(crate) fn virtualization_label(status: VirtualizationStatus) -> &'static str {
    match status {
        VirtualizationStatus::Available => "available",
        VirtualizationStatus::Unavailable => "unavailable",
        VirtualizationStatus::Unknown => "unknown",
    }
}

pub(crate) fn os_label(os: platform::OsFamily) -> &'static str {
    match os {
        platform::OsFamily::Linux => "linux",
        platform::OsFamily::Windows => "windows",
        platform::OsFamily::Macos => "macos",
        platform::OsFamily::Other => "other",
    }
}

pub(crate) fn join_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none reported".to_owned()
    } else {
        items.join(", ")
    }
}
