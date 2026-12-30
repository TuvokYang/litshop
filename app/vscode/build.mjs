import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
const here = path.dirname(fileURLToPath(import.meta.url));
await build({ absWorkingDir: here, entryPoints: process.argv.includes('--test') ? ['test/rpc.test.ts','test/peer.ts','test/recovery_ledger.test.ts'] : ['src/extension.ts'], outdir: 'dist', bundle: true, target: 'node20', platform: 'node', format: 'cjs', external: ['vscode'], nodePaths: [path.join(here,'node_modules')], sourcemap: false });
