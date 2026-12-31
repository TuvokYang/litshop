# Executable PTC plugins — proposed next step for task-local agent evolution

Current alpha.38 implements bounded declarative JSON recipes in `.agents/tools`, owner-reviewed per-project/profile pins in SQLite, exact native/XML registration and shared authorized local read-only dispatch. It does not execute arbitrary source code. See [WORKSPACE_PTC.md](WORKSPACE_PTC.md).

## Target organization

```text
<research workspace>/
  .agents/
    skills/
    workflows/
    tools/
      <tool-slug>/
        manifest.json
        index.ts       # or main.py, selected by manifest
        tests/
        log/
          compile.log
          execution.log
```

The research Agent can create or edit source and tests through existing workspace tools and approved sandbox execution. File creation alone never authorizes the plugin. Manifest records version, tool name, description, JSON input/output schemas, entrypoint, content fingerprint, declared host-tool requirements and runtime budgets. Pin an exact reviewed immutable version by device and research/task policy; no arbitrary override of built-in tool names or provider settings. Source remains with the research and can be synchronized; execution trust remains device-local.

## Host-side execution boundary

```ts
// Conceptual future interface (not implemented by the current recipe runner).
export async function run(input: {query: string}, ctx: ToolContext) {
  const results = await ctx.call("search_library", {query: input.query});
  return ctx.project(results, ["id", "title"]);
}
```

The runtime grants only a typed mediated `ctx.call` and deterministic local computations; the worker must not receive library or workspace control roots, process environment, credentials or raw provider configuration. Every native tool child invocation enters the same checked handler, under the current task/session epoch and transport cancellation guard, and cannot outgrow its original permissions. Mutations and external accesses still require the applicable host review. Tool results are untrusted data. Bound execution time, CPU, memory, stack/depth, child call count, resource size and output. No package manager/network dependency installation on load.

The application manages its compiler. A version-pinned TypeScript compiler compiles and type-checks an inert source snapshot against a constrained host bridge declaration, rather than executing user build scripts or arbitrary tsconfig plugins. Python source gets a controlled syntax compilation check; syntax success is not static type safety. Compile and execution diagnostics are bounded, sanitized and saved under the exact tool directory log/; do not modify source files when compiling. Compiler artifacts live in host-owned immutable version cache, and the workspace logs and source do not grant trust.

An executable TS or Python backend requires actual enforceable isolation (e.g. a vetted standalone runtime with the reviewed host bridge and OS/MXC sandbox). Node's vm alone is not a security boundary. No trusted-unsandboxed fallback for Agent-authored tools, no automatic escalation, no generated shell. Fail clearly if the mandatory sandbox is unavailable. Keep provider-neutral registration/dispatch, so Dline can later host the same native tool contract.

Mutation to a plugin creates a new candidate version; validate, test, inspect declared capabilities, and explicitly activate the exact digest. Existing sessions retain frozen registry versions until new session or authorized compaction/handoff. A tools-authoring skill may describe the procedure but must not confirm its own permissions. Preserve historical execution receipts and failures so a research can reproduce the method. This is task/workspace-local evolution, not modification of Litshop's core or policy.
