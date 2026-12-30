# Native workspace artifact verification

`verify_workspace_artifact` is an independently selected read-only native
ACP / strict XML capability. An existing file-read/transaction-list grant
does not include it automatically. It uses the existing separately reviewed
project workspace (not the literature library); the lease supplies the
exact project identity and generation. The agent cannot choose a root or
replace that project binding.

Required arguments: portable relative `path`, exact canonical UUID
`receipt_id`, lowercase `expected_sha256` of the current artifact.
Optional `expected_previous_sha256` is accepted only for a replacement,
where it must equal the committed receipt's recorded predecessor digest.
No arbitrary file path, directory traversal, direct execution or network.

The owner-confined handle backend reads the exact transaction intent and
matching committed marker for the current project's artifact. It then hashes
the entire current regular file (up to the existing 64 MiB workspace limit)
with a fixed 64 KiB buffer, retaining no content bytes. A replacement also
hashes the entire retained previous resource, even when the optional prior
expectation was omitted. It verifies both current and previous digests and
sizes again, then checks receipt identity, root/parent and current authority.
Absent, interrupted, mismatched, revoked, over-budget or unsupported-platform
requests fail closed. Create and Restore have no predecessor digest; a
restore proves its own receipt and current bytes, not the entire prior
restoration lineage.

The result contains only the exact bound project/generation, relative target,
receipt ID, kind, verified current digest/size and optional verified previous
digest/size. No current or historical data bytes, raw journal contents,
absolute paths, command outputs or conversation history are returned.
`execution_verified`, `restore_lineage_verified`, and
`scientific_validity_verified` remain false. Byte and receipt verification
does not establish scientific reproducibility, program execution, correctness
or author authenticity. General command execution remains independently
gated by the uncompleted MXC containment acceptance.
