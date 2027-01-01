# Owner Rules and event-driven task turns

## Implemented owner backend and native authoring source

Global, research, and exact-task owner Rules are bounded lists of text in the
device-private SQLite catalog beside the saved Agent registry. They are not
Agent tools, workspace files, model profile payloads, or Coordinator edits.
Owner review is explicit and single-use, checks exact scope and row revision,
and saves a new version (including an empty version for clearing). The
catalog is existing-only during launch capture; missing means no configured
Rules, while an invalid/replaced catalog is an error. The v1 schema admits
only the exact Rules table and its primary-key index, rechecked inside
read/write transactions; triggers, views or added columns are rejected.
Both the held owner edit and frozen launch capture the physical identity of
every existing local settings-parent directory component and its canonical
spelling, independently from the catalog file's identity or absence. The
same no-link/no-reparse chain and catalog witness are checked before and
after opening (including first create), inside schema/read/write transactions
and before/after commit; a new empty same-path directory or an unchanged
catalog moved into different ancestry cannot reuse an older review. This
is a cooperative owner-storage integrity fence, not an OS sandbox promising
protection against every post-check concurrent filesystem race. Rules are portable
text: the existing local-path and disclosure guards reject known credential
content and private path patterns.

The main Coordinator launch review and scheduled registered-role or saved
Executor attempt review capture the inherited global/research/task rows at
one read transaction. The host validates the same snapshot again at final
launch, not during active turns. Later edits cannot silently change the
already composed prompt; a stale pending launch needs fresh review.
Owner Rules remain separate from profile instructions, Coordinator task
rules, replacement role prose and any existing immutable graph rules. The
explicit conflict order is runtime and registered role restrictions first,
then the launch-frozen owner settings (global > research > task), then
pinned graph owner rules (global > research > task), then owner profile
rules, then Coordinator task rules. New owner settings do not rewrite the
old graph pin; legacy saved Executors receive the same hierarchy. The
graph and runtime capability boundaries are unchanged. Native and XML
scheduled child launches share the same reviewed task prompt; the main
Coordinator freezes its owner Rules with its initial reviewed setup.
A persistent Verifier uses its frozen reviewed base prompt for later
host-owned work batches. Historical/manual independent conversation
replay is not a new delegated attempt; no implicit Rules injection into
that recovery lane. This is device-local owner state, not an automatic
portable research-archive Rules migration.

Native GPUI Rules settings keep existing profile rules and expose a separate
Global Rules action. The actual selected research has Research Rules in its
existing task-board menu; exact Task Rules in the selected task menu; the
Coordinator header exposes both research and actual Coordinator task scope.
Standalone device settings do not synthesize a research or open another
scheduler. The scoped dialog uses the sole current StudyRunner and its live
result guard, captures the selected project generation and task revision, and
refuses any changed selection, scope, registry or scheduler owner. The
initial read pins the original row and database identity; editing only
changes the proposed list without replacing that CAS. Each of the up to
eight ordered entries preserves its own exact multiline text (maximum 1024
UTF-8 bytes); the explicit review escapes controls and invisible formatting,
shows current and proposed rows, and labels an empty proposal as clearing.
Apply consumes one held review; Cancel does not save; no-change does not
create or increment the catalog. Interactive SQLite waits are limited to
75ms at each lock admission; busy or stale review requires reopening, rather
than holding the UI for the standard backend's 2s timeout. Saving does not
refresh prompts, profiles, graph bindings or active actors. A committed save
returns a versioned receipt and notice; a later display failure cannot justify
repeating the same edit. This is a source checkpoint pending locked actual
GPUI/owner Rules acceptance. Native read/authoring RPC is separate.

## Next: typed event-to-turn templates (design only)

The existing exact graph TaskSlot/SignalPort links and Handoff journal
already deliver bounded evidence to a pending task's reviewed initial
prompt. Do not pretend this is an arbitrary prompt into a running ACP
conversation. A future event-trigger lane should be opt-in and independent
of the system-prompt snapshot:

1. Owner-reviewed immutable trigger contract: selected graph revision and
   task/role binding, input slot, canonical signal schema/version, available
   recipient mode, bounded portable turn template revision and digest.
   The Coordinator may propose task-local template changes only under
   explicit reviewed scope; no owner-rule/capability changes. A turn template
   cannot be a hidden replacement of the system prompt.
2. Reuse the sole durable Handoff/event ID and canonical route/digest.
   Validate the graph pin, source attempt, recipient task and exact
   project generation. Evidence enters a typed data field, never template
   instructions. No raw external path or secret in a message.
3. Claim exactly one queued event (or explicit typed bounded batch) for the
   selected recipient logical task/session epoch and fresh ready turn.
   A physical ACP Ready between XML tool rounds is not a fresh logical
   turn. Do not interrupt a running turn or manufacture a new session just
   to deliver an event. Pending recipients keep the existing admission path;
   a reviewed persistent/idle actor may have a dedicated next-turn policy.
4. At the existing SessionManager boundary, recheck the exact READY epoch,
   live grant, frozen template/Rules, recipient scope and disclosure policy;
   record durable one-use admission and actual physical turn receipt.
   Failed pre-send admission and uncertain post-send delivery are different
   terminal states. No automatic resend after uncertainty. Recovery is owner
   review against the original receipt, not a replay of the task generator.
5. Keep the same immutable system prompt and tool catalog. New Rules,
   templates, MCP/Skills or graph edits should affect only explicitly
   reviewed future task/turn configuration, never silently mutate an active
   prompt. No event-to-running-session adapter is implemented by this note.

Acceptance requires native and XML real-peer tests: duplicate/stale events,
same versus wrong recipient epoch/slot/schema, blocked running or XML
continuation, actual next-turn delivery, frozen template and owner layers,
uncertain receipt/recovery, and no credential or device-path disclosure.
