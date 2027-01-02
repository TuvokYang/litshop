import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import {mkdir,writeFile} from 'node:fs/promises';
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
const bundled=await build({metafile:true,write:false,absWorkingDir:here,entryPoints:{server:'src/main.ts','server.test':'test/server.test.ts','synthetic-agent-server':'src/synthetic_agent_main.ts','synthetic-agent.test':'test/synthetic_agent.test.ts','independent-agent-server':'src/independent_agent_main.ts','independent-agent.test':'test/independent_agent.test.ts'},outExtension:{'.js':'.cjs'},outdir:'dist',platform:'node',target:'node20',format:'cjs',bundle:true,nodePaths:[path.join(vscode,'node_modules')]});

// Keep even test entry bundles free from the retired imperative renderer. The
// shared DTOs and pure calculations remain reusable, but no legacy script can
// silently enter an HTTP runtime via a transitive re-export.
const retired=new Set(['index.ts','browser.ts','browser-menubar.ts','composer-popup.ts','research-view.ts','research-board-shell.ts','research-board-graph.ts','research-board-events.ts','research-task-history.ts','research-evidence-dialog.ts','research-graph-records.ts','task-card-hover.ts','projected-conveyor.ts','projected-scrollbar.ts','rich-content.ts','api-statistics.ts','artifact-tab-panel.ts','handoff-card.ts','library-index.ts','library-view.ts','library-preview.ts','agent-settings-index.ts','agent-settings-view.ts','native-independent-index.ts','native-research-index.ts','independent-chat-view.ts','quick-assistant-view.ts','quick-assistant-history-index.ts','preview.ts','synthetic-agent-preview.ts','independent-agent-preview.ts']);
const forbidden=Object.keys(bundled.metafile.inputs).filter(name=>{const normalized=name.replaceAll('\\','/');return normalized.includes('/ui/webview/src/')&&retired.has(path.basename(normalized));});
if(forbidden.length)throw Error('Retired renderer entered preview bundles: '+forbidden.join(', '));

for(const file of bundled.outputFiles){const parent=path.dirname(file.path);if(parent!==path.join(here,'dist'))throw Error('Unexpected preview output path');await mkdir(parent,{recursive:true});await writeFile(file.path,file.contents);}
