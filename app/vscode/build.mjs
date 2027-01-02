import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import {spawnSync} from 'node:child_process';
import {collectAngularOwnerAssets} from '../../ui/webview/angular/owner-assets.mjs';
import {mkdirSync,rmSync,writeFileSync} from 'node:fs';
const here = path.dirname(fileURLToPath(import.meta.url));
await build({ absWorkingDir: here, entryPoints: process.argv.includes('--test') ? ['test/rpc.test.ts','test/peer.ts','test/recovery_ledger.test.ts','test/webview_security.test.ts','test/library_inspector.test.ts','test/agent_settings_native.test.ts','test/native_owner_rules.test.ts','test/agent_settings_peer.ts','test/inbound_mcp_native.test.ts','test/inbound_mcp_peer.ts','test/native_independent_agent.test.ts','test/quick_assistant_history.test.ts','test/native_independent_peer.ts','test/native_research_agent.test.ts','test/native_task_replacement.test.ts','test/replacement_handoff_provenance.test.ts','test/native_research_peer.ts','test/native_graph_model.test.ts','test/native_resident_model.test.ts','test/native_resident_selection.test.ts','test/native_resident_original_model.test.ts'] : ['src/extension.ts'], outdir: 'dist', bundle: true, target: 'node20', platform: 'node', format: 'cjs', external: ['vscode'], nodePaths: [path.join(here,'node_modules')], sourcemap: false });


// One WebView renderer: build/package only Angular AOT owner entries.
// The old frontend remains outside the VSIX during the repository migration.
const shared=path.resolve(here,'../../ui/webview'),angular=path.join(shared,'angular');
const destination=path.join(here,'dist','webview');
rmSync(destination,{recursive:true,force:true});
mkdirSync(destination,{recursive:true});
const prepared=spawnSync(process.execPath,[path.join(angular,'prepare-assets.mjs')],{cwd:angular,stdio:'inherit'});
if(prepared.status!==0)process.exit(prepared.status??1);
const owners=[{name:'library',config:'production',input:'dist/browser'}];
for(const name of ['research','settings','independent','native-research','quick-history']){
 owners.push({name,config:'production,'+name+'-owner',input:'dist-owners/'+name+'-owner/browser'});
}
for(const owner of owners){
 const cli=spawnSync(process.execPath,[path.join(angular,'node_modules','@angular','cli','bin','ng.js'),'build','--configuration',owner.config,'--progress=false'],{cwd:angular,stdio:'inherit'});
 if(cli.status!==0)process.exit(cli.status??1);
 const input=path.join(angular,owner.input),output=path.join(destination,'angular-'+owner.name);
 const files=collectAngularOwnerAssets(input);
 for(const [name,bytes] of files){
  const target=path.join(output,name);mkdirSync(path.dirname(target),{recursive:true});writeFileSync(target,bytes);
 }
 writeFileSync(path.join(output,'owner.json'),JSON.stringify({version:1,owner:owner.name}));
}
