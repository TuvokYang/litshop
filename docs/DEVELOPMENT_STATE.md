# Development status

litshop is an independent Rust + GPUI literature and research workbench. V1 remains under implementation; see [V1_ACCEPTANCE.json](V1_ACCEPTANCE.json) and [V1_EXECUTION.md](V1_EXECUTION.md). Historical performance measurements and validation outputs are maintained outside the source repository. The rename does not establish new platform or performance acceptance.

V106: project name and Cargo package names updated; locked Linux CLI/Core/research/PDF and GPUI target typechecks passed; Python script and connector tests passed (49 tests). Native Windows execution has not been revalidated for this revision. See [RENAME.md](RENAME.md) for upgrade boundaries.
## 0.1.0-alpha.1 — ACP and file selection

- ACP catalog: Codex, Gemini CLI, OpenCode and Antigravity; detection, explicit download review, managed components and verified launch configuration. No automatic installation or sign-in.
- Network routing: independent registry, download and agent routes with environment/direct/explicit HTTP(S) or SOCKS proxy modes. This is process-level routing, not an OS network sandbox.
- File selection: separate helper process with cancellation, bounded lifetime and independent manual-path fallback; library writes remain with the app's existing writer. Linux native GUI exercised both the real chooser and manual fallback with two verified persisted attachments.
- Linux actual official CLI installations and ACP v1 initialize verified for all four presets. Authentication and real model turns were not exercised. Windows x64 cross-build is not native desktop acceptance.
- The research workspace scheduler, expanded native tool dispatcher, MXC sandbox and provider research connectors are subsequent milestones, not included in this alpha. See [VERSIONING.md](VERSIONING.md) for development and release branch policy.
