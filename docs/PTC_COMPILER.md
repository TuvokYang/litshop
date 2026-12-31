# Workspace PTC compiler (host service)

The service is not a plugin executor or auto-grant. The existing declarative `ptc_*.json` format stays intact. This host API checks an explicitly selected executable plugin in a reviewed workspace. It is not a claim that ACP, native/XML registration, deployment of compiler packages or MXC execution already works end to end.

```text
<workspace>/.agents/tools/ptc_item_title/
  manifest.json
  index.ts          # or main.py; only one entry is selected
  tests/            # optional author resources; never automatically run
  log/compile.log   # bounded latest diagnostics; location never supplied by plugin
  log/execution.log # reserved for the execution service, not a compiler output
```

Minimal manifest:

```json
{"schema":1,"id":"ptc_item_title","version":"0.1.0","language":"typescript","entry":"index.ts","allowed_tools":["get_item"]}
```

```ts
export async function run(input: {id: string}, ctx: ToolContext) {
  return ctx.call("get_item", {id:input.id});
}
```

For Python, specify `"language":"python","entry":"main.py"` and define `def run(input,ctx): ...`. Python receives a syntax/bytecode-formation check, not type checking. No test, top-level expression, import or plugin build script is run by the compiler.

The host calls `discover_executable_tools`, then `PtcCompiler::compile` with a confined workspace lease and explicit diagnostic-write approval. This version is single-file, UTF-8, 64 KiB maximum. TypeScript performs semantic type checking against pinned ES5/Promise declarations and ToolContext using an in-memory compiler host and emits CommonJS. Project tsconfigs, external typing lookup and npm installation are not consulted. Compiler directives suppressing diagnostics are rejected. Checked bytes and dependency names are returned to the host, not installed. A version fingerprint covers exact manifest and source bytes, the driver, compiler version and checked output. A child tool invocation still needs the same authorized host handler as any other call.

Compiler distribution is separate: an installer-owned root contains `node/bin/node`, `python/bin/python3` (Windows: `node/node.exe`, `python/python.exe`) and `typescript-5.7.3/lib`. The fixed driver verifies the actual compiler JS and standard declarations before use; neither PATH nor project files can select a compiler. Missing or mismatching trusted packages fail closed. The published Windows installer is not asserted to contain these components. Host deployments may supply equivalent explicit trusted slots. Diagnostics retain codes, fixed descriptions, line and column, never source excerpts or absolute paths. Compilation does not imply a secure backend for running the checked code.

To run controlled compiler Rust integration tests, provide absolute trusted test-only `LITSHOP_TEST_PTC_NODE`, `LITSHOP_TEST_PTC_TS_LIB` and `LITSHOP_TEST_PTC_PYTHON` paths and run `cargo test --locked -p litshop-research --lib study_ptc_compiler::tests -- --include-ignored`.
