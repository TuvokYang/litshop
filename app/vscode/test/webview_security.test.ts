import { test } from 'node:test';
import assert from 'node:assert/strict';
import { productionWebviewHtml, angularLibraryWebviewHtml } from '../src/webview_security';
const template='<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="default-src \'none\';"><title>Litshop</title><link rel="stylesheet" href="gallery.css"><link rel="stylesheet" href="research.css"><link rel="stylesheet" href="rich-content.css"><link rel="stylesheet" href="api-statistics.css"></head><body><main id="workspace"></main><script type="module" src="index.js"></script></body></html>';
const base={cspSource:'https://*.vscode-cdn.net',scriptUri:'https://webview.vscode-cdn.net/assets/index.js',styles:{'gallery.css':'https://webview.vscode-cdn.net/assets/gallery.css','research.css':'https://webview.vscode-cdn.net/assets/research.css','rich-content.css':'https://webview.vscode-cdn.net/assets/rich-content.css','api-statistics.css':'https://webview.vscode-cdn.net/assets/api-statistics.css'},nonce:'syntheticNonceForTest12'};
test('shared production document keeps component mount, has nonce local-module CSP, no network or inline scripts',()=>{
  const page=productionWebviewHtml(template,base);
  assert.match(page,/Content-Security-Policy/);
  assert.match(page,/connect-src &#39;none&#39;/);assert.match(page,/img-src https:\/\/\*\.vscode-cdn\.net data:/);assert.match(page,/frame-src &#39;none&#39;/);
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
  const migrationOwners=process.env.LITSHOP_TEST_ANGULAR_OWNERS==='1'?['library','research','settings','independent','native-research','quick-history']:[];
  const legacyAssets=['agent-settings-contract.js','agent-settings-index.js','agent-settings-view.js','agent-settings.css','api-statistics.css','api-statistics.js','artifact-document.js','artifact-tab-panel.js','browser-host.js','browser.css','chat-history-assembly.js','composer-popup.js','contracts.js','coordinator-history-presentation.js','coordinator-presentation.js','evidence-client.js','gallery.css','handoff-card.js','handoff-client.js','handoff-presentation.js','icons','independent-chat-view.js','index.html','index.js','library-contracts.js','library-index.js','library-view.js','library.css','library.html','native-independent-contract.js','native-independent-index.js','native-independent.css','native-research-contract.js','native-research-index.js','native-research.css','projected-conveyor.js','projected-scrollbar.js','quick-assistant-history-contract.js','quick-assistant-history-index.js','quick-assistant-history.css','research-board-events.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','research-view.js','research.css','rich-content.css','rich-content.js','task-card-client.js','task-card-details.js','task-card-hover.js','two-phase-conveyor.js'];
  assert.deepEqual(assets.sort(),[...legacyAssets,...migrationOwners.map(name=>'angular-'+name)].sort());
  if(migrationOwners.length){
   const {collectAngularOwnerAssets}=await import('../../../ui/webview/angular/owner-assets.mjs');
   const source=path.resolve(__dirname,'../../../ui/webview/angular');
   for(const owner of migrationOwners){
    const folder=path.join(root,'angular-'+owner);
    assert.equal(await readFile(path.join(folder,'owner.json'),'utf8'),JSON.stringify({version:1,owner}));
    const expected=collectAngularOwnerAssets(path.join(source,owner==='library'?'dist/browser':'dist-owners/'+owner+'-owner/browser'));
    for(const [name,bytes] of expected)assert((await readFile(path.join(folder,name))).equals(bytes),owner+' '+name);
    const names=await readdir(folder);
    assert.deepEqual(names.sort(),[...new Set([...expected.keys()].map(name=>name.split('/')[0])),'owner.json'].sort());
   }
  }
  // Every shipped native entry (not merely its first script) must resolve
  // its transitive local ESM imports inside the explicit package allowlist.
  const seen=new Set<string>(),pending=['index.js','library-index.js','native-independent-index.js','native-research-index.js','agent-settings-index.js','quick-assistant-history-index.js'];
  while(pending.length){const name=pending.pop()!;if(seen.has(name))continue;seen.add(name);
    assert(assets.includes(name),'Missing packaged module '+name);
    const source=await readFile(path.join(root,name),'utf8');
    for(const match of source.matchAll(/(?:from\s*|import\s*\(\s*|import\s*)['"]\.\/([A-Za-z0-9_-]+\.js)['"]/g))pending.push(match[1]);
  }
  assert(seen.has('composer-popup.js')&&seen.has('projected-conveyor.js'));
  const real=await readFile(path.join(root,'index.html'),'utf8');
  assert(!real.includes('preview.js'));
  const rendered=productionWebviewHtml(real,base);
  assert.match(rendered,/<main id="workspace"><\/main>/);
  assert(!rendered.includes('preview.js'));
  const script=await readFile(path.join(root,'index.js'),'utf8');
  assert.match(script,/research\.ready/);assert.match(script,/ResearchView/);
  assert(!script.includes('preview.js'));assert(!script.includes('agent.settings.review'));
  const settings=await readFile(path.join(root,'agent-settings-index.js'),'utf8');
  assert.match(settings,/agent\.settings\.ready/);assert.match(settings,/AgentSettingsView/);assert(!settings.includes('agent_settings_peer')&&!settings.includes('fetch('));
  const history=await readFile(path.join(root,'quick-assistant-history-index.js'),'utf8');
  const historyContract=await readFile(path.join(root,'quick-assistant-history-contract.js'),'utf8');
  assert.match(history,/quickAssistant\.archiveReady/);
  assert.match(history,/quickAssistant\.archiveIntent/);
  assert.match(history,/textContent/);
  assert(!/\bfetch\s*\(|innerHTML|quickAssistant\.liveIntent/.test(history));
  assert.match(historyContract,/decodeQuickHistoryState/);
  const excludes=await readFile(path.join(__dirname,'..','.vscodeignore'),'utf8');
  assert(excludes.includes('dist/agent_settings_native.test.js')&&excludes.includes('dist/agent_settings_peer.js'));
  assert(excludes.includes('dist/quick_assistant_history.test.js')&&excludes.includes('dist/quick_assistant_history_actual*.cjs'));
  const library=await readFile(path.join(root,'library.html'),'utf8');
  const renderedLibrary=productionWebviewHtml(library,{variant:'library',cspSource:base.cspSource,scriptUri:'https://host/library-index.js',styles:{'gallery.css':'https://host/gallery.css','library.css':'https://host/library.css'},nonce:base.nonce});
  assert(!/img-src[^;]+data:/.test(renderedLibrary));assert.match(renderedLibrary,/<main id="workspace"><\/main>/);assert(!renderedLibrary.includes('library-preview'));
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
  const intent={version:1,type:'research.intent',projectId:'project-id',taskId:'project-id',expectedRevision:7,requestId:'webview-1',command:{kind:'select_task',taskId:'known-task'}};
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
  for(const bad of ['webview-0','webview-0002','webview-2.0','webview-9007199254740992','intent-2'])assert(!bridge.receive({...intent,requestId:bad}));
  // Wrong scope must not consume a high otherwise well-formed sequence.
  assert(!bridge.receive({...intent,requestId:'webview-900',expectedRevision:8}));
  for(let i=2;i<=300;i++){assert(bridge.receive({...intent,requestId:'webview-'+i}));assert(bridge.publish(snapshot))}
  assert.equal(selected.length,300);assert(!bridge.receive(intent));assert(!bridge.receive({...intent,requestId:'webview-299'}));
  assert(bridge.receive({...intent,requestId:'webview-302'}));assert(bridge.publish(snapshot));assert(!bridge.receive({...intent,requestId:'webview-301'}));
  assert(!bridge.publish({...snapshot,canSend:true}));assert.equal(sent.at(-1)?.type,'research.clear');bridge.dispose();assert(!bridge.publish(snapshot));assert(!bridge.receive({version:1,type:'research.ready'}));
});

// The fixture constructs real generated protobuf shapes, not a fabricated
// running Agent. Host mapping and the shared closed decoder must agree.
import {create} from '@bufbuild/protobuf';
import {ResearchProgressHeaderSchema,ResearchTaskProjectionSchema,ResearchObservedExecutionSchema,ResearchTaskTimesSchema,ResearchAgentReceiptSchema,ResearchRoleReceiptSchema,ResearchCommittedTaskSummarySchema,ResearchSummarySourceSchema,ResearchSummaryProfileSchema,ResearchRole,ResearchTaskStatus} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {projectSnapshot} from '../src/research_progress_model';
import {decodeHostMessage} from '../../../ui/webview/src/contracts';

const metaProject='0d285f55-4806-4a2e-9d6e-2f9eb106a911';
const metaTask='1d285f55-4806-4a2e-9d6e-2f9eb106a911';
const metaAttempt='2d285f55-4806-4a2e-9d6e-2f9eb106a911';
const metaBinding='3d285f55-4806-4a2e-9d6e-2f9eb106a911';
const otherProject='4d285f55-4806-4a2e-9d6e-2f9eb106a911';
const metaGeneration=9007199254740993n;
const metaHeader=create(ResearchProgressHeaderSchema,{
  scope:{viewId:'5d285f55-4806-4a2e-9d6e-2f9eb106a911',projectId:metaProject,projectGeneration:metaGeneration,scheduleRevision:40n,scheduleSha256:'a'.repeat(64)},
  projectName:'Fixture study',scheduleInitialized:true,totalTasks:1,taskProgress:{done:0,total:1},todoProgress:{done:0,total:1}
});
const metaPending=create(ResearchTaskProjectionSchema,{
  id:metaTask,revision:10n,title:'Authored task title',status:ResearchTaskStatus.PENDING,todoProgress:{done:0,total:1},
  assignedAgent:{profileId:'fixture-profile',profileRevision:3n,binding:{id:metaBinding,revision:4n}},
  assignedRole:{projectId:metaProject,projectGeneration:metaGeneration,bindingId:metaBinding,bindingRevision:4n,profileId:'fixture-profile',profileRevision:3n,role:ResearchRole.EXECUTOR,name:'Assigned role'}
});
const metaRunning=create(ResearchTaskProjectionSchema,{
  ...metaPending,status:ResearchTaskStatus.RUNNING,activeRun:metaAttempt,times:create(ResearchTaskTimesSchema,{lastRun:metaAttempt}),
  actualAttemptAgent:create(ResearchAgentReceiptSchema,{profileId:'fixture-profile',profileRevision:3n,profileName:'Actually started profile',executableSha256:'a'.repeat(64),promptSha256:'b'.repeat(64),
    role:create(ResearchRoleReceiptSchema,{projectId:metaProject,projectGeneration:metaGeneration-1n,bindingId:metaBinding,bindingRevision:3n,role:ResearchRole.REVIEWER,name:'Historical actual role'})}),
  committedSummary:create(ResearchCommittedTaskSummarySchema,{
    source:create(ResearchSummarySourceSchema,{projectId:metaProject,projectGeneration:metaGeneration,taskId:metaTask,taskRevision:10n,sourceRevision:12n,attemptId:metaAttempt}),
    profile:create(ResearchSummaryProfileSchema,{profileId:'independent-summary-profile',profileRevision:2n}),title:'研'.repeat(16),overview:'究'.repeat(128),committedAtMs:200n
  })
});
const metaSnapshot=(row:typeof metaPending,selected=false)=>projectSnapshot(metaHeader,{rows:[row],total:1},{rows:[],total:0},selected?row:undefined);
const metaMessage=(snapshot:ResearchSnapshot)=>({version:1,type:'research.snapshot',snapshot});
test('exact role projection: pending assignment is not an actual attempt, six roles and uint64 preserved',()=>{
  for(const [role,display] of [[ResearchRole.COORDINATOR,'coordinator'],[ResearchRole.EXECUTOR,'executor'],[ResearchRole.REVIEWER,'reviewer'],[ResearchRole.VERIFIER,'verifier'],[ResearchRole.WRITER,'writer'],[ResearchRole.RESEARCHER,'researcher']] as const){
    const row=create(ResearchTaskProjectionSchema,{...metaPending,assignedRole:{...metaPending.assignedRole!,role}});
    const snapshot=metaSnapshot(row);
    const view=snapshot.progress!.tasks![0];
    assert.equal(snapshot.progress!.projectGeneration,metaGeneration.toString());
    assert.equal(view.assignedRole!.role,display);
    assert.equal(view.assignedRole!.taskId,metaTask);
    assert.equal(view.assignedRole!.taskRevision,'10');
    assert.equal(view.assignedRole!.bindingRevision,'4');
    assert.equal(view.actualAgent,undefined);
    assert.equal(view.committedSummary,undefined);
    assert.equal(snapshot.role,undefined);
    assert.ok(decodeHostMessage(metaMessage(snapshot)));
  }
  for(const a of [
    {...metaPending.assignedRole!,projectId:otherProject},
    {...metaPending.assignedRole!,projectGeneration:metaGeneration-1n},
    {...metaPending.assignedRole!,bindingRevision:3n},
    {...metaPending.assignedRole!,profileRevision:2n},
    {...metaPending.assignedRole!,role:ResearchRole.UNSPECIFIED},
    {...metaPending.assignedRole!,role:ResearchRole.CUSTOM},
    {...metaPending.assignedRole!,role:999 as ResearchRole}
  ]){
    assert.equal(metaSnapshot(create(ResearchTaskProjectionSchema,{...metaPending,assignedRole:a})).progress!.tasks![0].assignedRole,undefined);
  }
});
test('exact committed summary projection: independent profile, unchanged authored title, legacy Unicode retained, stale omitted',()=>{
  for(const selected of [false,true]){
    const snapshot=metaSnapshot(metaRunning,selected);
    const row=selected?snapshot.progress!:snapshot.progress!.tasks![0];
    assert.equal(row.actualAgent!.role,'reviewer'); // real older-generation receipt
    assert.equal(row.assignedRole!.role,'executor'); // distinct present assignment
    assert.equal(row.committedSummary!.source.sourceRevision,'12');
    assert.equal(row.committedSummary!.source.attemptId,metaAttempt);
    assert.equal(row.committedSummary!.profile.profileId,'independent-summary-profile');
    assert.equal(row.committedSummary!.legacyText,false);
    assert.equal(row.committedSummary!.overview,'究'.repeat(128));
    assert.equal(snapshot.summary,undefined); // not an unverified live message
    assert.ok(decodeHostMessage(metaMessage(snapshot)));
  }
  const astral=create(ResearchTaskProjectionSchema,{...metaRunning,committedSummary:{...metaRunning.committedSummary!,title:'𐀀'.repeat(16),overview:'𐀀'.repeat(128)}});
  const astralDisplay=metaSnapshot(astral).progress!.tasks![0].committedSummary!;
  assert.equal(astralDisplay.legacyText,false); // Unicode codepoints, not UTF-16 code units
  assert.equal(astralDisplay.overview,'𐀀'.repeat(128));
  assert.ok(decodeHostMessage(metaMessage(metaSnapshot(astral))));
  const legacy=create(ResearchTaskProjectionSchema,{...metaRunning,committedSummary:{...metaRunning.committedSummary!,title:'研'.repeat(17),overview:'究'.repeat(129)}});
  const displayed=metaSnapshot(legacy).progress!.tasks![0].committedSummary!;
  assert.equal(displayed.legacyText,true);
  assert.equal(displayed.title,'研'.repeat(17));
  assert.equal(displayed.overview,'究'.repeat(129)); // no lossy truncation
  assert.ok(decodeHostMessage(metaMessage(metaSnapshot(legacy))));
  const src=metaRunning.committedSummary!.source!;
  for (const source of [
    {...src,projectId:otherProject},{...src,projectGeneration:metaGeneration-1n},
    {...src,taskId:otherProject},{...src,taskRevision:9n},
    {...src,sourceRevision:9n},{...src,sourceRevision:41n},{...src,attemptId:otherProject}
  ]){
    const row=create(ResearchTaskProjectionSchema,{...metaRunning,committedSummary:{...metaRunning.committedSummary!,source}});
    assert.equal(metaSnapshot(row).progress!.tasks![0].committedSummary,undefined);
  }
  for (const overview of ['坏'.repeat(700),'bad\x00text','bad\x01text','\uD800']){
    const row=create(ResearchTaskProjectionSchema,{...metaRunning,committedSummary:{...metaRunning.committedSummary!,overview}});
    assert.equal(metaSnapshot(row).progress!.tasks![0].committedSummary,undefined);
  }
  const foreign=create(ResearchTaskProjectionSchema,{...metaRunning,actualAttemptAgent:{...metaRunning.actualAttemptAgent!,role:{...metaRunning.actualAttemptAgent!.role!,projectId:otherProject}}});
  assert.equal(metaSnapshot(foreign,true).role,undefined);
  assert.equal(metaSnapshot(foreign).progress!.tasks![0].actualAgent!.role,undefined);
});
test('closed role/summary decoder rejects mixed scope, mismatched task or revision, injected fields and false legacy markers',()=>{
  const good=metaSnapshot(metaRunning);
  const cases:Array<(s:ResearchSnapshot)=>void>=[
    s=>{s.progress!.projectGeneration='9007199254740992'},
    s=>{s.progress!.tasks![0].assignedRole!.projectId=otherProject},
    s=>{s.progress!.tasks![0].assignedRole!.taskId=otherProject},
    s=>{s.progress!.tasks![0].assignedRole!.taskRevision='11'},
    s=>{s.progress!.tasks![0].taskRevision='41'},
    s=>{s.progress!.tasks![0].committedSummary!.source.attemptId=otherProject},
    s=>{s.progress!.tasks![0].committedSummary!.source.sourceRevision='41'},
    s=>{s.progress!.tasks![0].committedSummary!.source.sourceRevision='0012'},
    s=>{s.progress!.tasks![0].committedSummary!.legacyText=true},
    s=>{s.progress!.tasks![0].committedSummary!.overview='坏'.repeat(700)},
    s=>{Object.assign(s.progress!.tasks![0].assignedRole!,{privateProgram:'/private/provider'})},
    s=>{Object.assign(s.progress!.tasks![0].committedSummary!.profile,{credential:'NO'})},
    s=>{s.progress!.assignedRole=s.progress!.tasks![0].assignedRole}
  ];
  for(const mutate of cases){const value=structuredClone(good);mutate(value);assert.equal(decodeHostMessage(metaMessage(value)),undefined);}
  const detail=metaSnapshot(metaRunning,true);
  assert.ok(decodeHostMessage(metaMessage(detail)));
  const mismatch=structuredClone(detail);mismatch.taskId=otherProject;
  assert.equal(decodeHostMessage(metaMessage(mismatch)),undefined);
});

import type {TaskCardDetail,TaskCardDetailReply} from '../../../ui/webview/src/task-card-details';
test('VS Code actual bridge accepts exact task details separately from task selection and discards stale response',async()=>{
 const P='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',T='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',todo='cccccccc-cccc-4ccc-8ccc-cccccccccccc';
 const sent:HostMessage[]=[],details:TaskCardDetailReply[]=[],selected:unknown[]=[];let resolve:((value:TaskCardDetail)=>void)|undefined,calls=0;
 const bridge=new SharedResearchBridge(m=>sent.push(m),x=>selected.push(x),()=>{calls++;return new Promise(resolveFn=>{resolve=resolveFn})},m=>details.push(m));
 const snapshot:ResearchSnapshot={projectId:P,taskId:P,revision:7,taskTitle:'Retained board',status:'pending',progress:{selection:'project',projectTitle:'Retained board',projectGeneration:'3',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[{id:T,title:'Task',status:'pending',taskRevision:'5',todoCounts:{done:0,total:1}}]},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
 assert(bridge.publish(snapshot));assert(bridge.receive({version:1,type:'research.ready'}));const query={projectId:P,generation:'3',revision:7,taskId:T,taskRevision:'5'},request={version:1,type:'research.task-card-details.request',requestId:'card-detail-1',query};
 assert(!bridge.receive({...request,query:{...query,generation:'4'}}));assert(!bridge.receive({...request,query:{...query,taskRevision:'6'}}));assert(!bridge.receive({...request,query:{...query,taskId:'dddddddd-dddd-4ddd-8ddd-dddddddddddd'}}));assert(bridge.receive(request));assert(!bridge.receive(request));await Promise.resolve();assert.equal(calls,1);
 const result:TaskCardDetail={...query,total:1,hasMore:false,todos:[{id:todo,title:'Retained real metadata',status:'pending'}]};resolve!(result);await new Promise(r=>setTimeout(r,0));assert.equal(details.length,1);assert.equal(details[0].detail.taskId,T);assert.equal(sent.length,1,'no research.clear on card inspection');assert.equal(selected.length,0);
 assert(bridge.receive({...request,requestId:'card-detail-2'}));await Promise.resolve();bridge.clear();resolve!(result);await new Promise(r=>setTimeout(r,0));assert.equal(details.length,1,'late result discarded after clear');assert.equal(selected.length,0);
 assert(bridge.publish(snapshot));assert(!bridge.receive(request));
 for(let i=3;i<=300;i++){assert(bridge.receive({...request,requestId:'card-detail-'+i}));await Promise.resolve();resolve!(result);await new Promise(r=>setImmediate(r))}
 assert.equal(calls,300);assert.equal(details.length,299);assert(!bridge.receive(request));assert(!bridge.receive({...request,requestId:'card-detail-299'}));bridge.dispose();
});

test('observed execution totals stay separate from latest physical turn and reject fabricated coverage',()=>{
  const execution={startedAttempts:2n,recordedAttempts:1n,archivedPhysicalStarts:3n,linkedPhysicalTurns:2n,
    providerTurns:1n,observedCallTurns:1n,unreportedTurns:0n,tokens:{read:150n,write:150n,readCache:150n,inputTotal:300n},
    observedModelCalls:2n,providerToolCalls:2n,nativeToolCalls:1n,linkedWallMs:4000n,averageWallTps:37.5,observedWallRpm:30,cacheHitPercent:50};
  const row=create(ResearchTaskProjectionSchema,{...metaRunning,execution:create(ResearchObservedExecutionSchema,execution)});
  for(const selected of [true,false]){
    const view=metaSnapshot(row,selected);
    const totals=(selected?view.progress!:view.progress!.tasks![0]).execution!;
    assert.equal(totals.coverage,'observed_only');assert.equal(totals.linkedPhysicalTurns,2);
    assert.equal(totals.write,150);assert.equal(totals.writeCache,undefined);assert.equal(totals.peakReportedTps,undefined);
    assert.equal(totals.distinctObservedToolCalls,undefined);assert.equal(totals.averageWallTps,37.5);
    assert.equal(view.stats,undefined);assert.equal(decodeHostMessage(metaMessage(view))?.type,'research.snapshot');
    const dirty=structuredClone(view);const changed=(selected?dirty.progress!:dirty.progress!.tasks![0]).execution!;
    Object.assign(changed,{credential:'forbidden'});assert.equal(decodeHostMessage(metaMessage(dirty)),undefined);
  }
  for(const invalid of [
    {...execution,recordedAttempts:3n},{...execution,linkedPhysicalTurns:4n},
    {...execution,unreportedTurns:1n},{...execution,distinctObservedToolCalls:3n+1n},
  ])assert.equal(metaSnapshot(create(ResearchTaskProjectionSchema,{...metaRunning,execution:create(ResearchObservedExecutionSchema,invalid)})).progress!.tasks![0].execution,undefined);
  const missing=metaSnapshot(create(ResearchTaskProjectionSchema,{...metaRunning,execution:undefined}));
  assert.equal(missing.progress!.tasks![0].execution,undefined);
});

test('native main Coordinator offer and history are independently issued; stale or child identities cannot select main',async()=>{
 const P='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',C='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',T='cccccccc-cccc-4ccc-8ccc-cccccccccccc';
 const s:ResearchSnapshot={projectId:P,taskId:P,revision:7,taskTitle:'Project',status:'pending',progress:{selection:'project',projectTitle:'Project',projectGeneration:'3',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[{id:T,title:'Child',status:'pending',todoCounts:{done:0,total:0}}]},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
 const main={projectId:P,generation:'3',viewRevision:7,main:{conversationId:C,revision:'7',phase:'closed' as const,name:'Actual Coordinator',title:'Actual main',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
 const history={projectId:P,generation:'3',viewRevision:7,conversationId:C,mainRevision:'7',availability:'available' as const,totalTurns:1,turns:[{index:0,startedMs:1,endedMs:2,outcome:'completed' as const,profileName:'Actual Agent',userText:'Recorded request',assistantText:'Recorded reply'}],hasMore:false};
 const published:unknown[]=[];let calls=0;
 const bridge=new SharedResearchBridge(()=>{},()=>{},undefined,undefined,async()=>{calls++;return {snapshot:main,history}},m=>published.push(m));
 assert(bridge.publish(s));assert(bridge.receive({version:1,type:'research.ready'}));assert(bridge.offerMain(main));
 const select={version:1,type:'research.coordinator.select',projectId:P,viewRevision:7,conversationId:C,mainRevision:'7'};
 for(const bad of [{...select,conversationId:T},{...select,mainRevision:'6'},{...select,viewRevision:6},{...select,path:'/private'}])assert(!bridge.receive(bad));
 assert(bridge.receive(select));assert(!bridge.receive(select));await new Promise(r=>setTimeout(r,0));assert.equal(calls,1);assert.equal((published[1] as any).type,'research.coordinator.snapshot');assert.deepEqual((published[1] as any).history,history);assert(!bridge.receive(select));bridge.dispose();
});

test('native task history accepts only the exact current issued last attempt and never an unrelated main archive',()=>{
 const P='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',T='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',A='cccccccc-cccc-4ccc-8ccc-cccccccccccc',B='dddddddd-dddd-4ddd-8ddd-dddddddddddd';
 const s:ResearchSnapshot={projectId:P,taskId:T,revision:7,taskTitle:'Task',status:'completed',progress:{selection:'task',projectTitle:'Project',projectGeneration:'3',taskRevision:'6',lastAttemptId:A,taskCounts:{done:1,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,attempts:[{id:A,status:'completed',times:{}},{id:B,status:'failed',times:{}}]},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
 const archive={projectId:P,generation:'3',viewRevision:7,taskId:T,attemptId:A,claimRevision:'5',availability:'available' as const,totalTurns:1,turns:[{index:0,startedMs:1,endedMs:2,outcome:'completed' as const,profileName:'Actual Agent',userText:'Actual task instruction',assistantText:'Actual report'}],hasMore:false};
 const out:unknown[]=[];const bridge=new SharedResearchBridge(()=>{},()=>{},undefined,undefined,undefined,m=>out.push(m));assert(bridge.publish(s));assert(bridge.receive({version:1,type:'research.ready'}));
 for(const forged of [{...archive,attemptId:B},{...archive,taskId:P},{...archive,viewRevision:6},{...archive,generation:'4'}])assert(!bridge.publishTaskHistory(forged));
 assert(bridge.publishTaskHistory(archive));assert.deepEqual(out,[{version:1,type:'research.task-history.snapshot',history:archive}]);bridge.clear();assert(!bridge.publishTaskHistory(archive));bridge.dispose();
});

import {decodeHandoffHistory,type HandoffHistory,type HandoffNavigation} from '../../../ui/webview/src/handoff-presentation';
import {handoffRow,readHandoffSnapshot} from '../src/handoff_history_model';
import {create as createProto} from '@bufbuild/protobuf';
import {ResearchHandoffRowSchema,ResearchHandoffRouteSchema,ResearchHandoffEndpointKind,ResearchHandoffDirection,ResearchHandoffKind,ResearchHandoffState,ResearchArchiveAvailability,ResearchProgressPageSchema,TaskHistoryPageSchema,HandoffHistoryPageSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
test('native Handoff row projection resolves both endpoint titles/icons from same verified tasks and navigation cannot select arbitrary id',async()=>{
 const src='11111111-1111-4111-8111-111111111111',dst='22222222-2222-4222-8222-222222222222',project='33333333-3333-4333-8333-333333333333',event='44444444-4444-4444-8444-444444444444';
 const raw=createProto(ResearchHandoffRowSchema,{eventId:event,projectGeneration:3n,sequence:10n,revision:11n,source:{kind:ResearchHandoffEndpointKind.TASK,participantId:src,revision:3n},target:{kind:ResearchHandoffEndpointKind.TASK,participantId:dst,revision:4n},direction:ResearchHandoffDirection.OUTGOING,kind:ResearchHandoffKind.RESULT,state:ResearchHandoffState.API_ADMITTED,summary:'真实交接',createdMs:1700000000000n,updatedMs:1700000001000n});
 const tasks=[{id:src,title:'旧任务',taskRevision:'3',status:'completed' as const,todoCounts:{done:0,total:0}},{id:dst,title:'新任务',taskRevision:'4',status:'running' as const,todoCounts:{done:0,total:0}}];
 const row=handoffRow(raw,tasks);assert.equal(row.source.title,'旧任务');assert.equal(row.target.title,'新任务');assert.equal(row.target.location,'exact');
 const epoch='55555555-5555-4555-8555-555555555555',attempt='66666666-6666-4666-8666-666666666666';
 const physical=createProto(ResearchHandoffRowSchema,{...raw,target:{...raw.target!,attemptId:attempt,sessionEpoch:epoch}}),physicalTasks=[tasks[0],{...tasks[1],lastAttemptId:attempt,actualAgent:{name:'Current',role:'verifier' as const}}];
 const archivedTasks=[physicalTasks[0],{...physicalTasks[1],status:'completed' as const,taskRevision:'6'}];
 const witness=new Map([[dst+':'+attempt,{sessionEpoch:epoch,claimRevision:4n}]]);
 const wrongEpoch=new Map([[dst+':'+attempt,{sessionEpoch:src,claimRevision:4n}]]);
 assert.equal(handoffRow(physical,physicalTasks,undefined,'3',witness).target.location,'historical'); // active, never jump into a different conversation
 assert.equal(handoffRow(physical,archivedTasks).target.location,'historical');
 const verified=handoffRow(physical,archivedTasks,undefined,'3',witness);assert.equal(verified.target.location,'exact');assert.equal(verified.target.role,'verifier');
 assert.equal(handoffRow(physical,archivedTasks,undefined,'3',wrongEpoch).target.location,'historical');
 assert.equal(handoffRow(physical,[tasks[0],{...archivedTasks[1],lastAttemptId:src}],undefined,'3',witness).target.location,'historical'); // retried task
 assert.equal(handoffRow(physical,[tasks[0],{...archivedTasks[1],taskRevision:'3'}],undefined,'3',witness).target.location,'historical'); // impossible backwards revision
 assert.equal(handoffRow(physical,archivedTasks,undefined,'3',new Map([[dst+':'+attempt,{sessionEpoch:epoch,claimRevision:5n}]])).target.location,'historical'); // event before its physical claim
 const inferred=createProto(ResearchHandoffRowSchema,{...physical,target:{...physical.target!,sessionEpoch:undefined},receiveAttemptId:attempt,receiveSessionEpoch:epoch,admittedTurn:7n});
 assert.equal(handoffRow(inferred,archivedTasks,undefined,'3',witness).target.location,'exact');
 assert.equal(handoffRow(inferred,archivedTasks,undefined,'3',wrongEpoch).target.location,'historical');
 assert.equal(handoffRow(inferred,archivedTasks,undefined,'3').target.location,'historical');
 const pendingRecipient=createProto(ResearchHandoffRowSchema,{...inferred,target:{...inferred.target!,attemptId:undefined}});
 const pendingWitness=new Map([[dst+':'+attempt,{sessionEpoch:epoch,claimRevision:5n}]]);
 assert.equal(handoffRow(pendingRecipient,archivedTasks,undefined,'3',pendingWitness).target.location,'exact');
 assert.equal(handoffRow(pendingRecipient,archivedTasks,undefined,'3',witness).target.location,'historical'); // claim must follow original pending revision
 assert.equal(handoffRow({...pendingRecipient,state:ResearchHandoffState.QUEUED},archivedTasks,undefined,'3',pendingWitness).target.location,'historical');
 assert.equal(handoffRow(physical,archivedTasks,undefined,'4',witness).target.location,'historical');assert.notEqual(row.endpointWitness,verified.endpointWitness);
 const signal=createProto(ResearchHandoffRowSchema,{...pendingRecipient,source:{...pendingRecipient.source!,revision:3n,attemptId:attempt},route:createProto(ResearchHandoffRouteSchema,{outputPort:'result',inputSlot:'evidence',graphRevision:1n,schemaKind:2,schemaVersion:1,sourceTurn:1n,originProtocol:1,sourceSessionEpoch:epoch})});
 const sourceArchive=[{...archivedTasks[0],taskRevision:'7',lastAttemptId:attempt,actualAgent:{name:'Archived',role:'researcher' as const}},archivedTasks[1]];
 const sourceProof=new Map([[src+':'+attempt,{sessionEpoch:epoch,claimRevision:2n}]]);
 assert.equal(handoffRow(signal,sourceArchive,undefined,'3',sourceProof).source.location,'exact');assert.equal(handoffRow(signal,sourceArchive,undefined,'3',sourceProof).source.role,'researcher');
 assert.equal(handoffRow({...signal,route:undefined},sourceArchive,undefined,'3',sourceProof).source.location,'historical'); // ordinary handoff has no source epoch; never infer one

 // Use the actual production reader instead of merely injecting a map; both
 // held attempt projection and archived history page must prove the target.
 const header=createProto(ResearchProgressHeaderSchema,{scope:{projectId:project,projectGeneration:3n,scheduleRevision:34n}});
 const q={projectId:project,generation:'3',viewRevision:34,participant:{kind:'task' as const,id:src}};
 const page=createProto(HandoffHistoryPageSchema,{scope:header.scope,participantId:src,rows:[pendingRecipient]});
 const attemptPage=createProto(ResearchProgressPageSchema,{scope:header.scope,rows:{case:'attempts',value:{rows:[{taskId:dst,attemptId:attempt,claimRevision:5n,status:ResearchTaskStatus.SUCCEEDED}]}}});
 const archivedPage=createProto(TaskHistoryPageSchema,{scope:header.scope,taskId:dst,attemptId:attempt,claimRevision:5n,availability:ResearchArchiveAvailability.AVAILABLE,sessionEpoch:epoch});
 const reads:string[]=[];
 const reader={canReadHandoffHistory:true,canReadTaskHistory:true,readHandoffHistory:async()=>page,readResearchProgress:async()=>attemptPage,readTaskHistory:async(_h:unknown,id:string,a:string,c:bigint)=>{reads.push(id+':'+a+':'+c);return archivedPage}};
 const read=await readHandoffSnapshot(reader,header,q,archivedTasks);assert.equal(read.rows[0]?.target.location,'exact');assert.deepEqual(reads,[dst+':'+attempt+':5']);
 for(const mismatched of [{...archivedPage,sessionEpoch:src},{...archivedPage,attemptId:src},{...archivedPage,claimRevision:4n},{...archivedPage,availability:ResearchArchiveAvailability.UNAVAILABLE}])assert.equal((await readHandoffSnapshot({...reader,readTaskHistory:async()=>mismatched},header,q,archivedTasks)).rows[0]?.target.location,'historical');
 assert.equal((await readHandoffSnapshot(reader,header,q,physicalTasks)).rows[0]?.target.location,'historical');

 const task=(id:string,title:string):ResearchSnapshot=>({projectId:project,taskId:id,revision:34,taskTitle:title,status:'completed',progress:{selection:'task',projectTitle:'测试研究',projectGeneration:'3',taskCounts:{done:1,total:2},todoCounts:{done:0,total:0},transcriptAvailable:false},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]});
 const source=task(src,'旧任务'),target=task(dst,'新任务'),history=decodeHandoffHistory({projectId:project,generation:'3',viewRevision:34,participant:{kind:'task',id:src},rows:[row],hasMore:false})!;
 const other=decodeHandoffHistory({...history,participant:{kind:'task',id:dst},rows:[{...row,direction:'incoming'}]})!;
 const messages:unknown[]=[],navs:HandoffNavigation[]=[];
 const bridge=new SharedResearchBridge(m=>messages.push(m),undefined,undefined,undefined,undefined,m=>messages.push(m),async()=>undefined,async q=>{navs.push(q);return {task:target,handoffs:other}});
 assert.equal(bridge.publish(source),true);assert.ok(bridge.receive({version:1,type:'research.ready'}));assert.equal(bridge.publishHandoffHistory(history),true);
 const query={projectId:project,generation:'3',viewRevision:34,participant:{kind:'task',id:src},eventId:event,target:{kind:'task',id:dst}};
 const detail={version:1,type:'research.handoff-detail.request',requestId:'handoff-1',query:{projectId:project,generation:'3',viewRevision:34,participant:{kind:'task',id:src},eventId:event}};
 for(let i=1;i<=300;i++){assert(bridge.receive({...detail,requestId:'handoff-'+i}));await new Promise(r=>setImmediate(r))}
 assert(!bridge.receive(detail));assert.equal(messages.filter(m=>(m as {type:string}).type==='research.handoff-detail.response').length,300);
 const command={version:1,type:'research.handoff.navigate',requestId:'handoff-301',query};
 assert.equal(bridge.receive({...command,requestId:'handoff-1000',query:{...query,target:{kind:'task',id:src}}}),false);
 assert.equal(bridge.receive({...command,requestId:'handoff-1001',query:{...query,viewRevision:33}}),false);
 assert.equal(bridge.receive(command),true);await new Promise(r=>setTimeout(r,20));
 assert.equal(navs.length,1);assert.equal(bridge.receive(command),false);
 const snapshots=messages.filter((m):m is {type:string;history:HandoffHistory}=>!!m&&typeof m==='object'&&'type'in m&&(m as {type:string}).type==='research.handoff-history.snapshot');
 assert.deepEqual(snapshots.map(m=>[m.history.rows[0].eventId,m.history.rows[0].direction]),[[event,'outgoing'],[event,'incoming']]);
});

test('ordinary native research evidence only reads exact issued board scope and rejects arbitrary owner or task request',async()=>{
 const P='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',U='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',R='cccccccc-cccc-4ccc-8ccc-cccccccccccc';
 const s:ResearchSnapshot={projectId:P,taskId:P,revision:8,taskTitle:'Research',status:'pending',progress:{selection:'project',projectTitle:'Research',projectGeneration:'3',canReadEvidence:true,taskCounts:{done:0,total:0},todoCounts:{done:0,total:0},transcriptAvailable:false},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
 const q={projectId:P,generation:'3',viewRevision:8,selection:'references' as const,offset:0},responses:unknown[]=[];let calls=0;
 const bridge=new SharedResearchBridge(()=>{},undefined,undefined,undefined,undefined,undefined,undefined,undefined,async query=>{calls++;return {...query,selection:'references',total:1,rows:[{referenceId:R,referenceGeneration:'3',unitId:U,unitRevision:'2',title:'Source',association:'attached_exact',claimCount:0}]}},r=>responses.push(r));
 assert(bridge.publish(s));assert(bridge.receive({version:1,type:'research.ready'}));const request={version:1,type:'research.evidence.request',requestId:'evidence-1',query:q};
 for(const bad of [{...request,query:{...q,projectId:U}},{...request,query:{...q,generation:'4'}},{...request,query:{...q,approval:true}}])assert(!bridge.receive(bad));
 assert(bridge.receive(request));assert(!bridge.receive(request));await new Promise(r=>setTimeout(r,20));assert.equal(calls,1);assert.equal(responses.length,1);assert(!bridge.receive(request));assert(bridge.publish(s));assert(!bridge.receive(request));
 for(let i=2;i<=300;i++){assert(bridge.receive({...request,requestId:'evidence-'+i}));await new Promise(r=>setImmediate(r))}
 assert.equal(calls,300);assert.equal(responses.length,300);assert(!bridge.receive({...request,requestId:'evidence-299'}));bridge.clear();assert(!bridge.receive({...request,requestId:'evidence-301'}));bridge.dispose();
});

 test('permanent title is independent of fresh overview and exact scope; survives pending retry without invented summary',async()=>{
 const {taskDisplayTitle}=await import('../../../ui/webview/src/contracts');
 const fresh=create(ResearchTaskProjectionSchema,{...metaRunning,permanentTitle:'首次固定标题'});
 const retry=create(ResearchTaskProjectionSchema,{...metaPending,revision:13n,permanentTitle:'首次固定标题'});
 for(const [source,hasOverview] of [[fresh,true],[retry,false]] as const){
   for(const selected of [false,true]){
     const snap=metaSnapshot(source,selected), row=selected?snap.progress!:snap.progress!.tasks![0];
     assert.equal(row.permanentTitle,'首次固定标题');assert.equal(Boolean(row.committedSummary),hasOverview);assert.equal(snap.taskTitle,selected?'Authored task title':metaHeader.projectName);
     assert.equal(taskDisplayTitle(source.title,row.permanentTitle),'首次固定标题');assert(decodeHostMessage(metaMessage(snap)));
   }
 }
 const astral=create(ResearchTaskProjectionSchema,{...metaPending,permanentTitle:'𐀀'.repeat(16)});assert.equal(metaSnapshot(astral).progress!.tasks![0].permanentTitle,'𐀀'.repeat(16));
 for(const malformed of ['',' '.concat('标题'),'研'.repeat(17),'含\u0085控制','含\u0000控制','\ud800']){
   const row=create(ResearchTaskProjectionSchema,{...metaPending,permanentTitle:malformed});assert.throws(()=>metaSnapshot(row),/permanent task title/);
 }
 const old=metaSnapshot(metaRunning);assert(old.progress!.tasks![0].committedSummary);assert.equal(old.progress!.tasks![0].permanentTitle,undefined);
 assert.equal(taskDisplayTitle(metaRunning.title,old.progress!.tasks![0].permanentTitle),metaRunning.title);
 const wrongRevision=metaSnapshot(retry);delete wrongRevision.progress!.tasks![0].taskRevision;assert.equal(decodeHostMessage(metaMessage(wrongRevision)),undefined);
 const wrongProject=metaSnapshot(retry);wrongProject.progress!.permanentTitle='错误作用域';assert.equal(decodeHostMessage(metaMessage(wrongProject)),undefined);
});


test('Angular owner document adds no network or execution permission and carries no preview marker',()=>{
 const html=angularLibraryWebviewHtml({cspSource:'https://host',scriptUri:'https://host/angular-library/main.js',styleUri:'https://host/angular-library/styles.css',locale:'zh-CN',nonce:'abcdefghijklmnop'});
 assert(html.includes('<lit-app></lit-app>'));
 assert(html.includes('src="https://host/angular-library/main.js"'));
 assert(html.includes('href="https://host/angular-library/styles.css"'));
 assert(html.includes('connect-src &#39;none&#39;'));
 assert(html.includes('base-uri &#39;none&#39;'));
 assert(!html.includes('read-only-library-preview'));
 assert(!html.includes('unsafe-eval'));
 assert.equal((html.match(/<script /g)||[]).length,1);
 assert.throws(()=>angularLibraryWebviewHtml({cspSource:"https://host; connect-src *",scriptUri:'x',styleUri:'y',locale:'zh-CN',nonce:'abcdefghijklmnop'}));
});

test('each Angular owner uses its exact entry and a closed host CSP',async()=>{
 const {angularOwnerWebviewHtml}=await import('../src/webview_security');
 for(const owner of ['research','settings','independent','native-research','quick-history'] as const){
  const root='https://host/angular-'+owner;
  const html=angularOwnerWebviewHtml({owner,cspSource:'https://host',scriptUri:root+'/main.js',styleUri:root+'/styles.css',locale:'zh-CN',nonce:'abcdefghijklmnop'});
  assert(html.includes('<main id="workspace"></main>'));
  assert(html.includes('src="'+root+'/main.js"'));
  assert(html.includes('href="'+root+'/styles.css"'));
  for(const directive of ['connect-src','frame-src','worker-src','form-action','base-uri','object-src'])assert(html.includes(directive+' &#39;none&#39;'));
  assert(!html.includes('read-only-library-preview'));assert(!html.includes('unsafe-eval'));assert.equal((html.match(/<script /g)||[]).length,1);
 }
});
