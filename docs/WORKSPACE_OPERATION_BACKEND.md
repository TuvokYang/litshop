# Workspace operation boundary

Current development keeps the native workspace storage and existing reviewed
operation semantics. The experimental reversible execution/operation journal
belongs to a separate long-term feature. This boundary introduces neither
snapshots nor an undo/redo implementation.

## Current host call chain

```text
RPC / GPUI / ACP native and XML tool transport
                     |
         existing workspace registry + parser
                     |
      StudyWorkspaceToolLease  |  IndependentWorkspaceToolLease
      project generation/fence |  chat presence/binding fence
      selected tools, rights, exact owner review, cancel/revoke
                     |
               dispatch_operation
                     |
              WorkspaceOperationBackend
                     |
       NativeWorkspaceOperations (reviewed WorkspaceLease)
                     |
      existing handle-relative platform filesystem and receipts
```

The two tool leases retain separate authority, result scope, owner callback,
commit fencing, lifetime, and revocation. Only the common typed operation
dispatch, read/verification result projection, and native prepare/apply port
are shared. The result shape and tool registry are unchanged.

The adapter is not a root selector. It borrows a previously approved
`WorkspaceLease` and accepts only validated relative path requests. A prepared
native mutation binds its originating lease, its immutable review receipt
and exact bytes. The dispatcher returns the prepared object to the relevant
scope handler. That handler obtains the exact owner decision, rechecks the
existing approval/currentness guards and calls `apply`. The native adapter
uses the existing guarded commit; it cannot implicitly create a new
workspace, grant rights, or choose an owner decision. Read currentness,
unsafe paths, bounds, stale digest behavior, retained transaction data and
receipt verification continue to be enforced by the existing handlers and
lease. Review tokens never cross the external RPC or Agent wire.

Owner-only archive, sync, previews and environment sampling still use their
own existing scoped services/leases; they are not reimplemented as Agent
operations. The storage port is host-private and statically selected. A
future provider can be substituted at this point only after its admission
and failure behavior are tested against the original owner reviews and
scope fences.

## Program execution is a separate capability

The current build's execution admission boundary is
`execution_availability::ExecutionAvailability`; its build status, network
status and complete file-access audit remain unavailable. Linux MXC
packaging and Windows PSEC security holds are unchanged. No process launch
backend is selected by this refactor. A managed ACP connection, metadata
probe or test receipt is not authorization for workspace execution.

A future experimental execution provider should accept a typed,
host-authorized command request bound to the same reviewed workspace scope
and session, not a model-supplied host path or backend choice. It must
enforce process-tree containment, network policy, cancellation, before/after
payload retention and admission, and report actual commit/failure state.
It must remain separate from the existing native storage adapter so an
execution engine can be replaced without changing tool transport or GUI.
Do not send command secrets or private locators into the operation journal.

Any future reversible journal (WTE) must be separately admitted and tested,
preserve the original native mutation receipt semantics, and define explicit
conflict and crash recovery before release. No automatic fallback to an
uncontained shell, no simulated successful execution, no new public
undo/redo RPCs, and no changing stored workspaces are introduced here.
