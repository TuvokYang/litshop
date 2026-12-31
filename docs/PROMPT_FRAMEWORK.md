# Research prompt assembly and lifecycle

Design following the alpha.37 implementation review. This is a target interface for the common assembler; ordinary GPUI ACP, the main Coordinator and named scheduled tasks currently have separate call sites. Do not claim the complete unified assembler, inter-task delivery, or live context handoff before implementation.

## Separate host configuration from model-visible input

**AgentProfile remains entirely in the host/runtime.** It is not a prompt layer. The executable path, argv, cwd, proxy route, authorization data, account/balance, provider/model identifiers and profile revision must not be sent in system instructions or tool results. User-authored behavior rules are extracted as rules only, not a serialized profile. Task delegation receives a role, an allowed purpose or capability description and an opaque candidate handle; the host resolves the exact configured profile and version privately. Task execution receipts may identify a profile to the local owner, never as unneeded model input.

## Assembly layers

```text
FrozenSessionPrompt
  core research rules and evidence / authorization boundary
  role behavior (Coordinator, Executor, Verifier, Reviewer, Writer)
  user rules (separate from profile configuration)
  enabled skills and workflows (global -> workspace -> task)
  exact native or XML tool contract (same authoritative handler registry)

TaskContext
  research goal, immutable task title, current summary and TODOs
  dependency results and message envelopes as untrusted data
  association directory (title, DOI, URL, stable reference handle, availability)
  workspace-relative file/artifact references
  accepted compaction summary and retained complete original turns

TurnInput
  exact user input or authenticated other-task message
  explicitly selected references via @ / structured references
  capability-gated selected image, PDF, text attachment
  actual tool results as structured, attributed, untrusted data
```

Do not load all PDFs or arbitrary workspace roots into the model. Retrieve bounded authorized excerpts by reference and locator. The user can choose a reference explicitly to include its bibliographic identity; that inclusion grants no file access. A workspace reference uses a relative path, never the host absolute root. Missing evidence preserves identity for future recovery, and is marked unavailable.

Role behavior: coordinator organizes and can answer directly; executor performs the research action; verifier independently reproduces/checks measurements; reviewer assesses evidence, scope and conclusions; writer assembles evidence and citations and reports uncertainty. One coordinator per research group. Task titles are permanent, <=16 characters; progress summaries <=128. Skill text can guide activity but never extend permissions or override core constraints.

## Frozen generations and compression

At an explicit reviewed launch assign a prompt generation with prompt digest, role rules digest, selected extension fingerprints, available tool/schema fingerprints, and private runtime receipts. Keep these immutable for the existing session. Changing files, MCP, rules, PTC or skills only affects new sessions or a later explicit authorized handoff; does not auto-refresh a live provider.

Explicit compaction uses a separate summarizer with the dedicated compaction instruction and no host tools or MCP. Freeze complete source turns and hashes, plan contiguous bounded passes, preserve complete tool-call/result pairs and tail turns, require review of summary then persist immutable receipt. Retain original transcript in SQLite. A summary is untrusted context, not a replacement for core rules. Reassemble only after successful acceptance and explicitly authorized fresh epoch/handoff; commit the active replacement only after the new session genuinely starts, otherwise preserve the existing one. Current native summary modal truthfully saves a receipt but does not yet switch the active ACP session.

Token budgeting should distinguish actual provider counters from estimates. No fake token savings, automatic compression based on unsupported capability, arbitrary data truncation or silent tool widening. System prompt budget and runtime context budget are separate.

## Interfaces

A unified PromptAssembler takes typed rules, role instructions, extension snapshot, tool descriptors and transient context envelopes and builds a deterministic, inspected payload for ACP or the future Dline EXE adapter. Tool registration is separate from authorization. The host owns model selection, private runtime receipts, permissions and the library/research/workspace domain. Dline can later own execution and reusable sessions while consuming typed prompt/tool contributions; avoid duplicating the task loop or the entire provider profile in prompts.

Acceptance: exact same frozen inputs produce same digest; changing a toggle has zero effect during current session; new launch reflects the approved digest; profile fields and absolute paths absent from model input; stale/invalid references are rejected; direct @ reference only sent on explicit user submission; failed compaction/launch leaves original session usable; actual dependency and A2A messages are distinguished from host instruction text.
