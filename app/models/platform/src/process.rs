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
    sample_processes_where(|_| true)
}

/// Snapshot processes matching `interesting`, plus all of their descendants.
///
/// Descendants are included even when their own name does not match, because
/// callers sum resource use over whole process trees. The expensive
/// `status`/`cmdline` reads are limited to those processes: on a desktop the
/// emulator tree is a few dozen PIDs out of thousands.
pub fn sample_processes_where(interesting: impl Fn(&str) -> bool) -> Vec<ProcessInfo> {
    #[cfg(target_os = "linux")]
    {
        linux::sample(interesting)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = interesting;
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
    use super::{HashSet, ProcessInfo, parse_stat, parse_vm_rss_bytes};
    use std::fs;
    use std::path::{Path, PathBuf};

    struct StatOnly {
        pid: u32,
        ppid: u32,
        comm: String,
        cpu_ticks: u64,
    }

    pub(super) fn sample(interesting: impl Fn(&str) -> bool) -> Vec<ProcessInfo> {
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        // First pass: `stat` only. This is one small read per PID and gives us
        // the parent links needed to keep complete process trees.
        let mut stat_rows = Vec::new();
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let path = proc_path(pid, "stat");
            let Ok(stat) = fs::read_to_string(&path) else {
                continue;
            };
            let Some((comm, parent, cpu_ticks)) = parse_stat(&stat) else {
                continue;
            };
            stat_rows.push(StatOnly {
                pid,
                ppid: parent,
                comm,
                cpu_ticks,
            });
        }

        let mut keep: HashSet<u32> = stat_rows
            .iter()
            .filter(|process| interesting(&process.comm))
            .map(|process| process.pid)
            .collect();
        // Include descendants of a match so the whole tree is available.
        loop {
            let mut added = false;
            for process in &stat_rows {
                if keep.contains(&process.ppid) {
                    added |= keep.insert(process.pid);
                }
            }
            if !added {
                break;
            }
        }
        if keep.is_empty() {
            return Vec::new();
        }

        // Second pass: only the processes we actually need pay for the larger
        // `status` and `cmdline` reads.
        let mut processes = Vec::with_capacity(keep.len());
        for process in stat_rows {
            if !keep.contains(&process.pid) {
                continue;
            }
            let status = fs::read_to_string(proc_path(process.pid, "status")).unwrap_or_default();
            processes.push(ProcessInfo {
                pid: process.pid,
                ppid: process.ppid,
                comm: process.comm,
                cmdline: read_cmdline(&proc_path(process.pid, "cmdline")),
                rss_bytes: parse_vm_rss_bytes(&status),
                cpu_ticks: process.cpu_ticks,
            });
        }
        processes
    }

    fn proc_path(pid: u32, name: &str) -> PathBuf {
        let mut path = PathBuf::from("/proc");
        path.push(pid.to_string());
        path.push(name);
        path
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
#[cfg(any(target_os = "linux", test))]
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
#[cfg(any(target_os = "linux", test))]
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
