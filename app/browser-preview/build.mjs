import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
const here=path.dirname(fileURLToPath(import.meta.url));
const vscode=path.resolve(here,'../vscode');
const require=createRequire(path.join(vscode,'package.json'));
const {build}=require('esbuild');
const shared=path.resolve(here,'../../ui/webview');
const angular=path.join(shared,'angular');
if(!process.argv.includes('--service-only')){
  for(const script of ['build:preview','build:fixtures']){
    const result=spawnSync('npm',['run',script],{cwd:angular,stdio:'inherit'});
    if(result.status!==0)process.exit(result.status??1);
  }
}
const checked=spawnSync(process.execPath,[require.resolve('typescript/lib/tsc.js'),'-p','tsconfig.json'],{cwd:here,stdio:'inherit'});
if(checked.status!==0)process.exit(checked.status??1);
// Transitional compatibility tests intentionally build the old renderer.
// Normal and service-only preview builds do not read or generate its assets.
if(process.argv.includes('--legacy-regression')){
  const r=spawnSync(process.execPath,[path.join(shared,'build.mjs')],{cwd:shared,env:{...process.env,TSC_JS:require.resolve('typescript/lib/tsc.js')},stdio:'inherit'});
  if(r.status!==0)process.exit(r.status??1);
}
await build({absWorkingDir:here,entryPoints:{server:'src/main.ts','server.test':'test/server.test.ts','synthetic-agent-server':'src/synthetic_agent_main.ts','synthetic-agent.test':'test/synthetic_agent.test.ts','independent-agent-server':'src/independent_agent_main.ts','independent-agent.test':'test/independent_agent.test.ts'},outExtension:{'.js':'.cjs'},outdir:'dist',platform:'node',target:'node20',format:'cjs',bundle:true,nodePaths:[path.join(vscode,'node_modules')]});
