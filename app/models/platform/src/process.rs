//! Host process sampling for resource accounting.
//!
//! The emulator is a launcher process that owns a tree of QEMU workers, so
//! per-VM CPU and memory use must be summed over a whole process subtree. This
//! module reads `/proc` on Linux and returns plain snapshots; it performs no
//! interpretation of which process belongs to which VM.

use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Linux `USER_HZ`: the unit used by the CPU counters in `/proc/<pid>/stat`.
pub const CLOCK_TICKS_PER_SECOND: u64 = 100;

/// One process from a `/proc` snapshot.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub comm: String,
    pub cmdline: Vec<String>,
    /// Resident set size in bytes, read from `VmRSS`.
    pub rss_bytes: u64,
    /// User plus system CPU time in [`CLOCK_TICKS_PER_SECOND`] units.
    pub cpu_ticks: u64,
}

impl ProcessInfo {
    /// Value of a `--flag value` or `--flag=value` command-line argument.
    pub fn arg_value(&self, flag: &str) -> Option<&str> {
        if let Some(value) = self.cmdline.iter().find_map(|arg| {
            arg.strip_prefix(flag)
                .and_then(|rest| rest.strip_prefix('='))
        }) {
            return Some(value);
        }
        self.cmdline
            .windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    }
}

/// Snapshot every process visible to this user.
///
/// Processes that exit while `/proc` is being walked are skipped.
pub fn sample_processes() -> Vec<ProcessInfo> {
    #[cfg(target_os = "linux")]
    {
        linux::sample()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Collect `root` and all of its descendants from a snapshot.
pub fn process_tree(processes: &[ProcessInfo], root: u32) -> Vec<&ProcessInfo> {
    let mut by_pid: HashMap<u32, &ProcessInfo> = HashMap::with_capacity(processes.len());
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for process in processes {
        by_pid.insert(process.pid, process);
        children.entry(process.ppid).or_default().push(process.pid);
    }

    let mut tree = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if !visited.insert(pid) {
            continue;
        }
        if let Some(process) = by_pid.get(&pid) {
            tree.push(*process);
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    tree
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{ProcessInfo, parse_stat, parse_vm_rss_bytes};
    use std::fs;
    use std::path::Path;

    pub(super) fn sample() -> Vec<ProcessInfo> {
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut processes = Vec::new();
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some(process) = read_process(pid) {
                processes.push(process);
            }
        }
        processes
    }

    fn read_process(pid: u32) -> Option<ProcessInfo> {
        let base = format!("/proc/{pid}");
        let stat = fs::read_to_string(format!("{base}/stat")).ok()?;
        let (comm, parent, cpu_ticks) = parse_stat(&stat)?;
        let status = fs::read_to_string(format!("{base}/status")).unwrap_or_default();
        Some(ProcessInfo {
            pid,
            ppid: parent,
            comm,
            cmdline: read_cmdline(Path::new(&format!("{base}/cmdline"))),
            rss_bytes: parse_vm_rss_bytes(&status),
            cpu_ticks,
        })
    }

    fn read_cmdline(path: &Path) -> Vec<String> {
        let Ok(bytes) = fs::read(path) else {
            return Vec::new();
        };
        bytes
            .split(|byte| *byte == 0)
            .filter(|argument| !argument.is_empty())
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect()
    }
}

/// Parse `pid`, `comm`, `ppid`, and user+system CPU ticks from
/// `/proc/<pid>/stat`. `comm` may contain spaces and parentheses, so the
/// fields after it are located from the last `)`.
fn parse_stat(stat: &str) -> Option<(String, u32, u64)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = stat.get(open + 1..close)?.to_owned();
    let fields: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    // Field 3 is the state, so `ppid` (field 4) is index 1 and `utime`/`stime`
    // (fields 14 and 15) are indices 11 and 12.
    let ppid = fields.get(1)?.parse().ok()?;
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some((comm, ppid, utime.saturating_add(stime)))
}

/// Parse `VmRSS` (reported in KiB) from `/proc/<pid>/status`.
fn parse_vm_rss_bytes(status: &str) -> u64 {
    for line in status.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key != "VmRSS" {
            continue;
        }
        let Some(kib) = value
            .split_whitespace()
            .next()
            .and_then(|raw| raw.parse::<u64>().ok())
        else {
            return 0;
        };
        return kib.saturating_mul(1024);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "1234 (qemu-system-x86 (headless)) S 1 1234 1234 0 -1 4194560 \
                        100 0 0 0 25 7 0 0 20 0 6 0 900 1000 200 18446744073709551615";

    #[test]
    fn parses_stat_with_parentheses_in_comm() {
        let (comm, ppid, ticks) = parse_stat(STAT).expect("stat");
        assert_eq!(comm, "qemu-system-x86 (headless)");
        assert_eq!(ppid, 1);
        assert_eq!(ticks, 32);
    }

    #[test]
    fn parses_vm_rss_in_bytes() {
        let status = "Name:\tqemu\nVmRSS:\t  524288 kB\n";
        assert_eq!(parse_vm_rss_bytes(status), 524_288 * 1024);
        assert_eq!(parse_vm_rss_bytes("Name:\tqemu\n"), 0);
    }

    #[test]
    fn finds_flag_values() {
        let process = ProcessInfo {
            pid: 1,
            ppid: 0,
            comm: "emulator".to_owned(),
            cmdline: vec![
                "emulator".to_owned(),
                "-avd".to_owned(),
                "bd-api29".to_owned(),
            ],
            rss_bytes: 0,
            cpu_ticks: 0,
        };
        assert_eq!(process.arg_value("-avd"), Some("bd-api29"));
        assert_eq!(process.arg_value("-port"), None);
    }

    #[test]
    fn process_tree_includes_descendants() {
        let process = |pid, ppid| ProcessInfo {
            pid,
            ppid,
            comm: String::new(),
            cmdline: Vec::new(),
            rss_bytes: 0,
            cpu_ticks: 0,
        };
        let processes = vec![
            process(10, 1),
            process(11, 10),
            process(12, 11),
            process(20, 1),
        ];
        let tree = process_tree(&processes, 10);
        let mut pids: Vec<u32> = tree.iter().map(|process| process.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, vec![10, 11, 12]);
    }
}
