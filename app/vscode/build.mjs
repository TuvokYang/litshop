import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import {spawnSync} from 'node:child_process';
import {collectAngularOwnerAssets} from '../../ui/webview/angular/owner-assets.mjs';
import {cpSync,mkdirSync,rmSync,writeFileSync} from 'node:fs';
const here = path.dirname(fileURLToPath(import.meta.url));
await build({ absWorkingDir: here, entryPoints: process.argv.includes('--test') ? ['test/rpc.test.ts','test/peer.ts','test/recovery_ledger.test.ts','test/webview_security.test.ts','test/library_inspector.test.ts','test/agent_settings_native.test.ts','test/native_owner_rules.test.ts','test/agent_settings_peer.ts','test/inbound_mcp_native.test.ts','test/inbound_mcp_peer.ts','test/native_independent_agent.test.ts','test/quick_assistant_history.test.ts','test/native_independent_peer.ts','test/native_research_agent.test.ts','test/native_task_replacement.test.ts','test/replacement_handoff_provenance.test.ts','test/native_research_peer.ts','test/native_graph_model.test.ts','test/native_resident_model.test.ts','test/native_resident_selection.test.ts','test/native_resident_original_model.test.ts'] : ['src/extension.ts'], outdir: 'dist', bundle: true, target: 'node20', platform: 'node', format: 'cjs', external: ['vscode'], nodePaths: [path.join(here,'node_modules')], sourcemap: false });


// Build the canonical shared UI once with the same locked TypeScript compiler.
// Copy only the actual production dependency closure into extension assets.
// The standalone preview stays in ui/webview/dist and never enters the VSIX.
const shared=path.resolve(here,'../../ui/webview');
const built=spawnSync(process.execPath,[path.join(shared,'build.mjs')],{
  cwd:shared,env:{...process.env,TSC_JS:path.join(here,'node_modules','typescript','lib','tsc.js')},stdio:'inherit',
});
if(built.status!==0)process.exit(built.status??1);
const destination=path.join(here,'dist','webview');
rmSync(destination,{recursive:true,force:true});
mkdirSync(destination,{recursive:true});
for(const name of ['index.html','index.js','research-view.js','composer-popup.js','projected-conveyor.js','projected-scrollbar.js','two-phase-conveyor.js','research-graph-records.js','research-evidence-presentation.js','research-evidence-dialog.js','evidence-client.js','rich-content.js','api-statistics.js','contracts.js','coordinator-presentation.js','coordinator-history-presentation.js','artifact-tab-panel.js','artifact-document.js','task-card-details.js','task-card-hover.js','task-card-client.js','gallery.css','research.css','rich-content.css','api-statistics.css','library.html','library-index.js','library-view.js','library-contracts.js','library.css','agent-settings-index.js','agent-settings-view.js','agent-settings-contract.js','agent-settings.css','native-independent-index.js','native-independent-contract.js','native-independent.css','quick-assistant-history-index.js','quick-assistant-history-contract.js','quick-assistant-history.css','native-research-index.js','native-research-contract.js','native-research.css','independent-chat-view.js','chat-history-assembly.js','browser-host.js','browser.css','research-board-events.js','handoff-presentation.js','handoff-card.js','handoff-client.js','icons']){
  cpSync(path.join(shared,'dist',name),path.join(destination,name),{recursive:true});
}


// During migration an explicit all-owner build packages the true Angular
// entries beside legacy output. Hosts select only their own exact manifest.
// The eventual cutover removes the legacy packager after parity acceptance.
if(process.argv.includes('--angular-library')||process.argv.includes('--angular-owners')){
  const angular=path.join(shared,'angular');
  const prepared=spawnSync(process.execPath,[path.join(angular,'prepare-assets.mjs')],{cwd:angular,stdio:'inherit'});
  if(prepared.status!==0)process.exit(prepared.status??1);
  const owners=[{name:'library',config:'production',input:'dist/browser'}];
  if(process.argv.includes('--angular-owners'))for(const name of ['research','settings','independent','native-research','quick-history']){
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
}
