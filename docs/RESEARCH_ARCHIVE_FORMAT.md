# Portable research archive v1 (.research)

A ZIP64 package carries one exact study UUID. It is not a library backup, a
workspace WebDAV snapshot, a provider configuration/session export, or a
permission token. The study's original directory UUID is reused on restoration;
a custom external workspace is captured into the normal workspace subtree.
Original source files stay in place. Existing research roots are never replaced.

- `research-manifest.json`: version, project UUID/generation/title, relative
  file names, byte lengths and SHA-256 digests, explicit workspace directory
  inventory including empty directories, excluded paths, missing literature,
  and portable result/reference expectations.
- `study.json`: validated canonical research envelope (references and complete
  lineage). Historical role binding IDs remain metadata; no provider profiles,
  tokens, executable paths, or permissions are installed by the archive.
- `schedule/study-scheduler.sqlite3`: full immutable scheduler event journal
  and projection state, captured only while no attempt or competing scheduler
  owner is active. Runtime locks are regenerated.
- `history.sqlite3`: project-filtered conversation, historical turn/telemetry and
  attachment archive. Scope, attachment hashes and historical identity are
  verified independently. Device authorization and provider account state are
  not copied. It remains under the restored research root as the retry source
  if local historical index publication fails.
- `workspace/…`: reviewed source files and directories, streamed from retained
  no-follow workspace file handles (10 GiB per file, 100 GiB total package).
  Credential/cache/control paths and unrelated hidden state are excluded;
  supported .agents skills/workflows/rules/tools are portable source, not
  automatically enabled tools. Transcripts and ordinary research files are
  user content and may contain manually embedded secrets; review before
  sharing the resulting archive.
- `literature/<UUID>.lit`: individual independently valid original units,
  including available tracked references and sealed study result units.
  New units are verified and inserted without replacing existing different
  history, while exact same-ID copies are reused. Missing originals retain
  metadata and are disclosed. DOI equality alone cannot replace an exact
  historical edition.

Publication uses a completed synchronized temporary file/directory and atomic
no-replace rename. All untrusted paths and ZIP entry types are checked;
content is streamed and exact inventory/size/hash revalidated. The workspace
is enumerated and streamed a second time before archive publication to detect
changes. This is a cooperative quiescent capture, not an OS-wide snapshot of
concurrent processes. On any conflict the study is not overwritten. The
individual literature commits are independently durable; an interruption can
leave validated units imported but no study root, and retry reuses identical
units. Local history index repair is explicit and idempotent from the retained
archive rather than importing the whole study again. High-level shared
active collection definitions and their ancestors are included in the manifest. Missing definitions are restored by immutable UUID; existing local collection moves/names remain unchanged. Same-name different-ID collisions retain the local definition and produce a restoration warning instead of mutating literature history.

Linux is tested; Windows secure path and atomic no-replace implementations
must pass native hardware acceptance. Unsupported filesystems/platforms fail
rather than silently using unsafe publication or bypassing confinement.
