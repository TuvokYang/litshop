// Invoked by crates/litshop-rpc/tests/stdio.rs with its own temporary synthetic data.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const [daemon,library,research]=process.argv.slice(2);
if(!daemon||!library||!research)throw new Error('Expected synthetic fixture arguments');
const run=spawnSync(process.execPath,['--test','--test-name-pattern=actual Rust daemon',fileURLToPath(new URL('../dist/rpc.test.js',import.meta.url))],{
  env:{...process.env,LITSHOP_TEST_RPC_DAEMON:daemon,LITSHOP_TEST_RPC_LIBRARY:library,LITSHOP_TEST_RPC_RESEARCH:research},
  stdio:'inherit',timeout:60000,windowsHide:true,
});
if(run.error||run.status!==0)process.exit(1);
