# 0003 - Local-only QMP with private run state

- Status: Accepted
- Date: 2026-11-18

## Context

QMP gives full control over a QEMU VM, including stopping it and reading device
state. Exposing QMP on a network interface would let other local users or
processes interfere with the VM. QEMU supports Unix-domain sockets on Unix-like
hosts and TCP on all hosts. Windows does not provide a Unix-domain socket path
in this implementation.

The VM also needs a working directory for QMP, QEMU logs, and future disk
metadata. That directory must not be world-readable.

## Decision

1. On Unix, create a per-run directory with mode `0700`, place the QMP socket
   inside it, and pass `-qmp unix:<path>,server=on,wait=off`.
2. Create QEMU stdout/stderr log files with mode `0600`.
3. On Windows, bind a loopback TCP listener on `127.0.0.1:0`, release it, and
   pass the selected port to QEMU as `-qmp tcp:127.0.0.1:<port>,...`.
4. Never bind QMP to `0.0.0.0` or a non-loopback interface.
5. Remove the Unix socket after the run. Retain logs for diagnostics.
6. Revisit the Windows transport before production; the port-allocation race
   and lack of per-user ACLs are accepted only for the PoC.

## Consequences

- QMP is not remotely reachable.
- The run directory name includes the VM name, timestamp, and process ID to avoid
  collisions.
- Deep `--run-dir` paths can exceed the Unix socket path limit; the CLI returns
  an actionable error rather than silently truncating.
- Future multi-user or service-mode deployments need a stronger Windows
  transport.

## Alternatives considered

- **QMP on TCP for all platforms**: simpler code, but unnecessarily exposes full
  VM control beyond the invoking user on Unix.
- **QMP over stdio**: would couple process lifetime and log handling to the QMP
  protocol; harder to reconnect.
- **Named pipes on Windows**: viable long-term, but more implementation and
  testing than the PoC justifies.
