import { test } from 'node:test';
import assert from 'node:assert/strict';
import { productionWebviewHtml } from '../src/webview_security';
const template='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'none\';"><title>Litshop</title><link rel="stylesheet" href="gallery.css"><link rel="stylesheet" href="research.css"></head><body><main id="workspace"></main><script type="module" src="index.js"></script></body></html>';
const base={cspSource:'https://*.vscode-cdn.net',scriptUri:'https://webview.vscode-cdn.net/assets/index.js',styles:{'gallery.css':'https://webview.vscode-cdn.net/assets/gallery.css','research.css':'https://webview.vscode-cdn.net/assets/research.css'},nonce:'syntheticNonceForTest12'};
test('shared production document keeps component mount, has nonce local-module CSP, no network or inline scripts',()=>{
  const page=productionWebviewHtml(template,base);
  assert.match(page,/Content-Security-Policy/);
  assert.match(page,/connect-src &#39;none&#39;/);
  assert.match(page,/script-src https:\/\/\*\.vscode-cdn\.net &#39;nonce-syntheticNonceForTest12&#39;/);
  assert.match(page,/<main id="workspace"><\/main>/);
  assert.match(page,/<script type="module" nonce="syntheticNonceForTest12" src="https:\/\/webview.vscode-cdn.net\/assets\/index.js"><\/script>/);
  // Styles need inline custom properties and dynamic input sizing. Scripts do not.
  assert.match(page,/style-src https:\/\/\*\.vscode-cdn\.net &#39;unsafe-inline&#39;/);
  assert(!/script-src[^;]+unsafe-(?:inline|eval)/.test(page));
  assert(!page.includes('command:'));
});
test('reject injected CSP, nonce, fixture, scripts and external resource references',()=>{
  for(const invalid of [{cspSource:"https://host; script-src *"},{nonce:"bad'nonce"}]){
    assert.throws(()=>productionWebviewHtml(template,{...base,...invalid}));
  }
  for(const invalid of [template.replace('index.js','preview.js'),template.replace('</body>','<script>alert(1)</script></body>'),template.replace('research.css','https://evil.test/x.css'),template.replace('<main id="workspace">','<main id="workspace" onclick="alert(1)">')])assert.throws(()=>productionWebviewHtml(invalid,base));
  const page=productionWebviewHtml(template,{...base,scriptUri:'https://host/assets?a="x"&b=<x>'});
  assert.match(page,/a=&quot;x&quot;&amp;b=&lt;x&gt;/);assert(!page.includes('a="x"'));
});

import { SharedResearchBridge } from '../src/shared_research_bridge';
test('unavailable read-only task bridge responds only to exact ready; all intents are denied',()=>{
  const sent:unknown[]=[];const bridge=new SharedResearchBridge(m=>sent.push(m));
  bridge.clear();assert.equal(sent.length,0);
  for(const malformed of [null,{type:'research.ready'},{version:2,type:'research.ready'},{version:1,type:'research.ready',command:'send'},{version:1,type:'research.intent',command:'send'}])assert(!bridge.receive(malformed));
  assert(bridge.receive({version:1,type:'research.ready'}));assert.deepEqual(sent,[{version:1,type:'research.clear'}]);
  assert(!bridge.receive({version:1,type:'research.ready'}));assert(!bridge.receive({version:1,type:'research.intent',command:'delete'}));
  bridge.clear();assert.equal(sent.length,2);
  bridge.dispose();bridge.clear();assert.equal(sent.length,2);
});

import {readFile,readdir} from 'node:fs/promises';
import path from 'node:path';
test('actual packaged shared production component is loaded; fixture and separate visual are absent',async()=>{
  const root=path.join(__dirname,'webview');
  const assets=await readdir(root);
  assert.deepEqual(assets.sort(),['contracts.js','gallery.css','icons','index.html','index.js','library-contracts.js','library-index.js','library-view.js','library.css','library.html','research-view.js','research.css']);
  const real=await readFile(path.join(root,'index.html'),'utf8');
  assert(!real.includes('preview.js'));
  const rendered=productionWebviewHtml(real,base);
  assert.match(rendered,/<main id="workspace"><\/main>/);
  assert(!rendered.includes('preview.js'));
  const script=await readFile(path.join(root,'index.js'),'utf8');
  assert.match(script,/research\.ready/);assert.match(script,/ResearchView/);
  assert(!script.includes('preview.js'));
  const library=await readFile(path.join(root,'library.html'),'utf8');
  const renderedLibrary=productionWebviewHtml(library,{variant:'library',cspSource:base.cspSource,scriptUri:'https://host/library-index.js',styles:{'gallery.css':'https://host/gallery.css','library.css':'https://host/library.css'},nonce:base.nonce});
  assert.match(renderedLibrary,/<main id="workspace"><\/main>/);assert(!renderedLibrary.includes('library-preview'));
  const libScript=await readFile(path.join(root,'library-index.js'),'utf8');assert.match(libScript,/library\.ready/);assert.match(libScript,/LibraryView/);assert(!libScript.includes('library-preview'));
  const icons=await readdir(path.join(root,'icons'));
  assert(icons.some(name=>name.endsWith('.svg')));
});

import type {ResearchSnapshot,HostMessage} from '../../../ui/webview/src/contracts';
test('read-only progress bridge permits only exact issued project task selection; all agent/artifact intents denied',()=>{
  const sent:HostMessage[]=[],selected:unknown[]=[];
  const bridge=new SharedResearchBridge(m=>sent.push(m),x=>selected.push(x));
  const snapshot:ResearchSnapshot={projectId:'project-id',taskId:'project-id',revision:7,taskTitle:'Synthetic research project',status:'pending',
    progress:{selection:'project',projectTitle:'Synthetic research project',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,
      canSelectTask:true,tasks:[{id:'known-task',title:'Known issued task',status:'claimed',todoCounts:{done:0,total:0}}]},
    todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
  assert(bridge.publish(snapshot));assert.equal(sent.length,0);
  assert(bridge.receive({version:1,type:'research.ready'}));assert.equal(sent[0].type,'research.snapshot');
  const intent={version:1,type:'research.intent',projectId:'project-id',taskId:'project-id',expectedRevision:7,requestId:'intent-1',command:{kind:'select_task',taskId:'known-task'}};
  for(const invalid of [
    {...intent,expectedRevision:8},{...intent,projectId:'elsewhere'},{...intent,taskId:'elsewhere'},
    {...intent,command:{kind:'select_task',taskId:'unknown-task'}},
    {...intent,command:{kind:'submit',text:'Run'}},{...intent,command:{kind:'stop'}},
    {...intent,command:{kind:'open_artifact',artifact:{},mode:'open'}},{...intent,command:{kind:'set_policy',enabled:true}},
  ])assert(!bridge.receive(invalid));
  assert.equal(selected.length,0);assert(bridge.receive(intent));assert.equal(selected.length,1);
  assert.deepEqual(selected[0],{projectId:'project-id',expectedRevision:7,taskId:'known-task'});
  assert.equal(sent.at(-1)?.type,'research.clear');assert(!bridge.receive(intent));
  assert(bridge.publish(snapshot));assert(!bridge.receive(intent)); // duplicate request after republish
  assert(!bridge.publish({...snapshot,canSend:true}));assert.equal(sent.at(-1)?.type,'research.clear');
});

import {create,type MessageInitShape} from '@bufbuild/protobuf';
import {ResearchProgressHeaderSchema,ResearchTaskProjectionSchema,ResearchTaskStatus} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {projectSnapshot} from '../src/research_progress_model';
import {decodeHostMessage} from '../../../ui/webview/src/contracts';
test('observed execution totals stay separate from latest physical turn and reject fabricated coverage',()=>{
  const project='4d285f55-4806-4a2e-9d6e-2f9eb106a911',task='5d285f55-4806-4a2e-9d6e-2f9eb106a911';
  const header=create(ResearchProgressHeaderSchema,{scope:{projectId:project,projectGeneration:2n,viewId:'6d285f55-4806-4a2e-9d6e-2f9eb106a911',scheduleRevision:7n,scheduleSha256:'a'.repeat(64)},projectName:'Fixture research',
    scheduleInitialized:true,totalTasks:1,taskProgress:{done:0,total:1},todoProgress:{done:0,total:1}});
  const make=(execution?:MessageInitShape<typeof ResearchTaskProjectionSchema>['execution'])=>create(ResearchTaskProjectionSchema,{id:task,revision:2n,title:'Observed task',status:ResearchTaskStatus.RUNNING,todoProgress:{done:0,total:1},execution});
  const snapshot=(row:ReturnType<typeof make>,selected=false)=>projectSnapshot(header,{rows:[row],total:1},{rows:[],total:0},selected?row:undefined);
  const message=(s:ResearchSnapshot)=>({version:1,type:'research.snapshot',snapshot:s});
  const execution={startedAttempts:2n,recordedAttempts:1n,archivedPhysicalStarts:3n,linkedPhysicalTurns:2n,
    providerTurns:1n,observedCallTurns:1n,unreportedTurns:0n,tokens:{read:150n,write:150n,readCache:150n,inputTotal:300n},
    observedModelCalls:2n,providerToolCalls:2n,nativeToolCalls:1n,linkedWallMs:4000n,averageWallTps:37.5,observedWallRpm:30,cacheHitPercent:50};
  for(const selected of [true,false]){
    const view=snapshot(make(execution),selected);
    const totals=(selected?view.progress!:view.progress!.tasks![0]).execution!;
    assert.equal(totals.coverage,'observed_only');assert.equal(totals.linkedPhysicalTurns,2);
    assert.equal(totals.write,150);assert.equal(totals.writeCache,undefined);assert.equal(totals.peakReportedTps,undefined);
    assert.equal(totals.distinctObservedToolCalls,undefined);assert.equal(totals.averageWallTps,37.5);
    assert.equal(view.stats,undefined);assert.equal(decodeHostMessage(message(view))?.type,'research.snapshot');
    const dirty=structuredClone(view);const changed=(selected?dirty.progress!:dirty.progress!.tasks![0]).execution!;
    Object.assign(changed,{credential:'forbidden'});assert.equal(decodeHostMessage(message(dirty)),undefined);
  }
  for(const invalid of [
    {...execution,recordedAttempts:3n},{...execution,linkedPhysicalTurns:4n},
    {...execution,unreportedTurns:1n},{...execution,distinctObservedToolCalls:4n},
  ])assert.equal(snapshot(make(invalid)).progress!.tasks![0].execution,undefined);
  assert.equal(snapshot(make()).progress!.tasks![0].execution,undefined);
});
