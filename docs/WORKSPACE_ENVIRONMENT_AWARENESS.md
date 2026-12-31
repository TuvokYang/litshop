# Workspace environment awareness

Register observations by category and lifecycle, not as ad hoc system prompt
text. The session host binds observations to a reviewed project and actor.
A reported executable or environment location is metadata, not a filesystem
or process execution grant.

| Category | Source | Mode |
|---|---|---|
| Resource | available bytes on the workspace volume; total capacity if supported | Continuous |
| Resource | elapsed-sample CPU utilization; total/used/available RAM | Continuous |
| Resource | low workspace volume (< 1 GiB), with explicit cleanup advice | Delta on threshold/state change; recompute current state |
| Python | selected Conda environments and Python virtual environments, verified location/version | Delta |
| Native | Node.js and C++ compiler inventory, verified location/version | Delta |
| Workspace | reviewed temporary-file cleanup candidates | On demand; no automatic deletion |

Startup and a successful context-compaction epoch rebuild a complete baseline;
subsequent delta delivery follows the existing acknowledgement contract. Unknown
or unsupported metrics are absent or explicitly unavailable, never zero-filled.
CPU utilization uses two measurements separated by a valid sample interval,
not load average or a fabricated first sample. Hardware metrics are aggregate
host observations, not per-process/activity inspection. Use the filesystem
handle bound to the authorized workspace to report free bytes on its actual
volume, not the process current directory or arbitrary drive.

Inventory discovery is bounded and nonblocking to the model loop. Only
host-registered or trusted well-known locations and the reviewed project
workspace may be inspected. Prefer read-only environment metadata or a fixed,
validated system executable version probe; never evaluate project-provided
scripts, execute arbitrary PATH binaries, or run shell activation hooks.
Return observed versions or an explicit unknown status. Use a project-
relative path, a home-relative display path, or an explicitly approved system
tool location. Do not export credentials, environment variables, private
external directory listings, or model profiles. A path advertised as
metadata cannot be passed as a blanket authorization for arbitrary reads.

Low disk space only triggers advisory text: identify candidate temporary
artifacts within the reviewed workspace and let the existing scoped tool and
review mechanism authorize each exact operation. No cleanup runs on the
entire volume, user home, or other project. Revalidate paths and identity at
commit, reject unsafe links/reparse targets and stale receipts, and preserve
source data on denial or cancellation.

A protocol-level host tool guard is not an OS sandbox for an externally
trusted ACP process. Do not claim strict host filesystem containment for a
native process unless an actually enforced and verified sandbox is in use.
Unsupported platform/resource features must be reported explicitly.
