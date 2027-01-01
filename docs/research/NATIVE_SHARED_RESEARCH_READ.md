# Native shared research read boundary

The canonical packaged research WebView remains the presentation. The
host-local `NativeResearchReadFacade` adapts the existing application RPC
read session and the unchanged `SharedResearchBridge`; it never accepts a
renderer project root, executable, provider, profile configuration, generic
RPC method, owner approval, or mutation. The trusted host supplies the
actual selected project summary from its reviewed read client. Project and
selection changes retire the prior view before a new read; close releases
the borrowed read lease, not the owner process.

The Research-side `StudyBoardSnapshot` is the same canonical scheduler
projection and journal revision for ordinary task data, the distinct main
Coordinator, and both original delegation formats. It has no new database
schema or journal action. Recorded-active Coordinator state is not proof of
a live provider. Existing dependencies remain independent of delegation and
organizational parent relations. The read-only board path never acquires the
scheduler writer or recovers a process.

## Actual acceptance on the Alpha85-based feature

The following checks were performed by the native integration harness,
not inferred from source syntax:

- Research backend source `1c0c5655d18ab429e756a8d6cde6fbe5dc8b164a`:
  locked Research test build completed (2m23s); the real SQLite
  `study_scheduler::board_snapshot::tests::board_snapshot_keeps_exact_main_and_legacy_provenance_without_recovery`
  passed (1/1). The actual controlled ACP
  `study_runner::actual_child_runtime::actual_native_group_delegation_auto_dispatch_two_children`
  passed (1/1, 5.49s), including the same-revision live/read-only board assertion.
- Facade source `88d98ae85e9d428235153e3873f88eb5d1f5db73`, combined
  candidate `0f8e7b92e2808483eff7a13d75366b22bcb9b0f8`: real Rust daemon
  opt-in `actual Rust daemon canonical native shared read facade preserves exact selected task and read-only journal`
  passed (735ms) against the finalized controlled Native Coordinator DAG
  fixture. Two framed facade tests passed; the structural event test exposed
  inconsistent synthetic Coordinator/TODO UUID bytes between RPC75 and
  RPC76 and is corrected in the fixture-only follow-up. No production
  decoder, provenance check, or authority changed to accommodate the fixture.
- Fixture correction `f347d5be1a1d7e9bdca58c67255c10d3faa21abe`, combined
  candidate `ec968e7d0c5571b24de13f13c3a82c65cccd7b04`: strict frontend
  build passed. All three framed facade tests passed the original exact
  Coordinator delegation and checklist provenance constraints. The full
  VS Code native suite reported 117 passed, 12 skipped, 0 failed (129 total).
  The separate opt-in case against the real Rust daemon and finalized DAG
  passed again (359ms). The broader shared WebView suite reported 142 of
  143 passing; this is not a claim of complete frontend acceptance.

Reproduce the targeted Rust tests with
`cargo test --locked --offline -p litshop-research --lib <exact-test-name> -- --exact --nocapture`
in the isolated canonical fixture environment. For the native shared host,
`cd app/vscode && node build.mjs --test && node --test --test-name-pattern='native shared read facade|canonical native shared read facade' dist/rpc.test.js`.
The daemon opt-in test uses the existing
`LITSHOP_TEST_PROGRESS_DAEMON/LIBRARY/RESEARCH/PROJECT_ID` fixture.

These results prove the specified read and projection paths; they do not
activate a desktop WebView launcher, a renderer write lane, scheduled
interactive task admission, an external provider, or Windows GUI acceptance.
