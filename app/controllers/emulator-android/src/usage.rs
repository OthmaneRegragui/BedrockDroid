//! Per-AVD host resource usage.
//!
//! The Android Emulator is a launcher process that owns a QEMU process tree.
//! Usage is the sum over that whole tree so the reported RAM and CPU match what
//! the VM actually costs the host. CPU is a delta between two `/proc` samples,
//! expressed the way `top` reports it: 100% is one fully busy host core.

use platform::process::{
    CLOCK_TICKS_PER_SECOND, ProcessInfo, process_tree, sample_processes_where,
};
use serde::Serialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `/proc` is cheap but not free; sampling once per second keeps the numbers
/// stable without adding measurable overhead to the UI thread.
const SAMPLE_INTERVAL: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Serialize)]
pub struct AvdUsage {
    pub avd: String,
    /// Launcher PID that roots the process tree.
    pub pid: u32,
    pub rss_bytes: u64,
    /// CPU summed across the tree, where 100% is one host core.
    pub cpu_percent: f32,
    /// Number of processes in the tree, including the launcher.
    pub processes: usize,
}

impl AvdUsage {
    /// CPU use relative to the VM's vCPU allocation, clamped to `0.0..=1.0`.
    pub fn cpu_share(&self, cpus: u8) -> f32 {
        if cpus == 0 {
            return 0.0;
        }
        (self.cpu_percent / f32::from(cpus) / 100.0).clamp(0.0, 1.0)
    }

    /// Resident memory relative to the configured guest RAM, clamped to `0.0..=1.0`.
    pub fn ram_share(&self, memory_mib: u32) -> f32 {
        if memory_mib == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let configured = memory_mib as f32 * 1024.0 * 1024.0;
        #[allow(clippy::cast_precision_loss)]
        let used = self.rss_bytes as f32;
        (used / configured).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Default)]
pub struct UsageMonitor {
    samples: Vec<AvdUsage>,
    previous: HashMap<u32, u64>,
    previous_at: Option<Instant>,
    last_sample: Option<Instant>,
}

impl UsageMonitor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Refresh usage at most once per [`SAMPLE_INTERVAL`].
    ///
    /// Returns `true` when a new sample was produced. Callers must only overwrite
    /// their displayed values on `true`; `take_samples()` empties the buffer, so
    /// reading it on throttled frames would make the values blink.
    ///
    /// `known` overrides AVD discovery for a session this process launched:
    /// the emulator's `-avd` argument is the primary mapping, but the PID we
    /// spawned is authoritative if the command line is ever rewritten.
    pub fn refresh(&mut self, known: Option<(&str, u32)>) -> bool {
        let now = Instant::now();
        if let Some(last) = self.last_sample
            && now.saturating_duration_since(last) < SAMPLE_INTERVAL
        {
            return false;
        }
        self.sample(now, known);
        true
    }

    #[must_use]
    pub fn samples(&self) -> &[AvdUsage] {
        &self.samples
    }

    /// Move the latest samples out, leaving an empty buffer for the next
    /// refresh. Callers that only display the values can use this instead of
    /// cloning the vector on every frame.
    #[must_use]
    pub fn take_samples(&mut self) -> Vec<AvdUsage> {
        std::mem::take(&mut self.samples)
    }

    #[must_use]
    pub fn for_avd(&self, avd: &str) -> Option<&AvdUsage> {
        self.samples.iter().find(|usage| usage.avd == avd)
    }

    fn sample(&mut self, now: Instant, known: Option<(&str, u32)>) {
        let processes = sample_processes_where(is_emulator_process);
        let roots = find_avd_roots(&processes, known);
        let elapsed = self.previous_at.map_or(0.0, |previous| {
            now.saturating_duration_since(previous).as_secs_f64()
        });

        let mut next = HashMap::with_capacity(roots.len());
        let mut samples = Vec::with_capacity(roots.len());
        for (avd, root) in roots {
            let tree = process_tree(&processes, root);
            if tree.is_empty() {
                continue;
            }
            let rss_bytes = tree.iter().map(|process| process.rss_bytes).sum();
            let ticks: u64 = tree.iter().map(|process| process.cpu_ticks).sum();
            let cpu_percent = self
                .previous
                .get(&root)
                .map_or(0.0, |previous| cpu_percent(*previous, ticks, elapsed));
            next.insert(root, ticks);
            samples.push(AvdUsage {
                avd,
                pid: root,
                rss_bytes,
                cpu_percent,
                processes: tree.len(),
            });
        }

        samples.sort_by(|left, right| left.avd.cmp(&right.avd));
        self.previous = next;
        self.previous_at = Some(now);
        self.samples = samples;
        self.last_sample = Some(now);
    }
}

fn cpu_percent(previous: u64, current: u64, elapsed_seconds: f64) -> f32 {
    if elapsed_seconds <= 0.0 || current < previous {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let delta = (current - previous) as f64;
    #[allow(clippy::cast_precision_loss)]
    let ticks_per_second = CLOCK_TICKS_PER_SECOND as f64;
    #[allow(clippy::cast_possible_truncation)]
    let percent = (delta / ticks_per_second / elapsed_seconds * 100.0) as f32;
    percent.max(0.0)
}

/// Map AVD names to the root of their process tree.
///
/// Only emulator and QEMU processes are considered, so an unrelated command
/// that happens to contain `-avd` cannot be mistaken for a VM.
fn find_avd_roots(processes: &[ProcessInfo], known: Option<(&str, u32)>) -> Vec<(String, u32)> {
    let mut roots: HashMap<String, u32> = HashMap::new();
    for process in processes {
        if !is_emulator_process(&process.comm) {
            continue;
        }
        let Some(name) = process.arg_value("-avd") else {
            continue;
        };
        // When both the launcher and a QEMU child carry the argument, the
        // launcher has the lower PID and its tree contains the child.
        roots
            .entry(name.to_owned())
            .and_modify(|pid| *pid = (*pid).min(process.pid))
            .or_insert(process.pid);
    }
    if let Some((name, pid)) = known
        && processes.iter().any(|process| process.pid == pid)
    {
        // The PID we spawned is authoritative: drop any stale mapping that
        // points at the same process under a different name.
        roots.retain(|_, root| *root != pid);
        roots.insert(name.to_owned(), pid);
    }
    roots.into_iter().collect()
}

fn is_emulator_process(comm: &str) -> bool {
    comm == "emulator" || comm.starts_with("emulator") || comm.starts_with("qemu-system")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, comm: &str, cmdline: &[&str]) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid: parent,
            comm: comm.to_owned(),
            cmdline: cmdline
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect(),
            rss_bytes: 0,
            cpu_ticks: 0,
        }
    }

    #[test]
    fn cpu_percent_uses_elapsed_time() {
        // 200 ticks over two seconds is one busy core.
        assert!((cpu_percent(100, 300, 2.0) - 100.0).abs() < 0.001);
        // A counter reset must not produce a negative number.
        assert!(cpu_percent(300, 100, 1.0).abs() < f32::EPSILON);
        assert!(cpu_percent(0, 100, 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn maps_avd_from_launcher_and_prefers_launcher_pid() {
        let processes = vec![
            process(10, 1, "emulator", &["emulator", "-avd", "bd-api29"]),
            process(11, 10, "qemu-system-x86_64", &["qemu", "-avd", "bd-api29"]),
            process(12, 1, "grep", &["grep", "-avd", "bd-api29"]),
        ];
        let roots = find_avd_roots(&processes, None);
        assert_eq!(roots, vec![("bd-api29".to_owned(), 10)]);
    }

    #[test]
    fn known_pid_overrides_discovery() {
        let processes = vec![process(20, 1, "emulator", &["emulator", "-avd", "other"])];
        let roots = find_avd_roots(&processes, Some(("bd-api29", 20)));
        assert_eq!(roots, vec![("bd-api29".to_owned(), 20)]);
    }

    #[test]
    fn usage_shares_are_bounded() {
        let usage = AvdUsage {
            avd: "bd-api29".to_owned(),
            pid: 1,
            rss_bytes: 3 * 1024 * 1024 * 1024,
            cpu_percent: 250.0,
            processes: 4,
        };
        assert!((usage.cpu_share(6) - 0.416_666_7).abs() < 0.001);
        assert!((usage.ram_share(4096) - 0.75).abs() < 0.001);
        assert!(usage.cpu_share(0).abs() < f32::EPSILON);
        assert!(usage.ram_share(0).abs() < f32::EPSILON);
    }
}
