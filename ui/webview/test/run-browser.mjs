// Keep real Chromium interaction checks separate from Node contract tests.
// Run every suite sequentially (each owns its test server and browser profile).
// Failure, including unavailable Chromium, is never reported as a pass/skip.
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import path from 'node:path';
const dir=fileURLToPath(new URL('.',import.meta.url));
const suites=['browser.mjs','agent-settings.browser.mjs','api-statistics.browser.mjs',
 'board-signal.browser.mjs','composer-controls.browser.mjs','handoff.browser.mjs',
 'native-independent.browser.mjs','native-research.browser.mjs','workbench-sidebar.browser.mjs'];
let passed=0;
for(const suite of suites){
 console.log('\n=== '+suite+' ===');
 const result=spawnSync(process.execPath,[path.join(dir,suite)],{cwd:path.dirname(dir),env:process.env,stdio:'inherit',timeout:180_000});
 if(result.status===0){passed++;continue}
 console.error(suite+' failed: '+(result.error?.message??result.signal??String(result.status)));
}
console.log('\nBrowser interaction suites: '+passed+'/'+suites.length+' passed.');
process.exitCode=passed===suites.length?0:1;
