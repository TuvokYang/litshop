# v100 recovery and import responsiveness

Reconstructed the missing v100 native and XML activity cards and structured write review from the exact v99 development checkpoint.

- Host-only ACP tool activity exposes name, call ID and status, not raw calls/results. Remote notifications cannot forge trusted cards.
- XML cards retain the exact original history, collapse only strictly accepted complete frames, and expose bounded exact details. Separate execution, result send, and native write confirmation remain.
- All mutation review fields, including future unknown fields and escaped invisible values, remain visible.
- Both .lit and Zotero import paths open an in-application path panel rather than synchronously invoking an OS dialog. Optional native browsing runs on a separate thread; stale or conflicting selections are ignored.
- Zotero import reports the snapshot, progress between units, relation and indexing phases. Cancellation is cooperative at safe boundaries; previously committed units remain and retry skips them. Original source read-only.
- Component controls are explicitly light to match the fixed light application shell.
- Linux import tests: 10 passed, optional 5 ignored; plugin tests: 50 passed, optional 4 ignored. The new child test verifies local host-only native activity and rejects forgeries, replays, foreign sessions and revoked authority.
- Windows x64 GUI and CLI cross-built with locked Rust 1.101.0, repeated offline build identical. GUI SHA256 144dab61e4f6029cdb48d08681fe7a6c0afc4ed60230a2466a642f168fc24327, CLI de379852a0cb53a216a499a49968f0bee5d1b03c3bf946078f46465c95b0bf37. Common Controls 6 manifest and in-memory D3DCompile verified.
- The user's v99 Windows screenshot establishes startup only; import froze and the shell/controls had conflicting colors. v100 is a manual-test candidate, not native Windows runtime verified. Linux GUI final build/test was interrupted by a second cloud reset; no claim of current Linux GUI end-to-end test.
- The exact source graph was restored from the saved patch after that reset and compared byte-for-byte with the graph shipped in the Windows candidate. All 14 V1 release gates remain open.

Synthetic manual fixture: 50 owned fictitious title records; SHA256 c3dfcfaf29dc494dff2f226713bc0468e408fd6dfc574bb65521c450f415d084. The fixture was imported correctly through the prior exact Linux CLI (50 new, no diagnostics, source hash unchanged). Latest importer's progress/cancel/retry regression separately passed.
