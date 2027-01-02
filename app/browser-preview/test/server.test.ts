import {test} from 'node:test';
import {createHash,randomUUID} from 'node:crypto';
import {spawn,execFileSync} from 'node:child_process';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,rm,readFile,cp,realpath,symlink,readdir} from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import http from 'node:http';
import {openPreview,previewScope} from '../src/server';
import {launchOptions} from '../src/launch_options';
import {metadataLookupQuery} from '../src/metadata_search';
import {LiveAssets} from '../src/assets';
import {LiveAngularAssets} from '../src/angular_assets';
import {decodeBoardEventBatch} from '../../../ui/webview/src/research-board-events';
import {BrowserReadHost,parsePreviewSelection} from '../../../ui/webview/src/browser-host';
const daemon=process.env.LITSHOP_PREVIEW_DAEMON,root=process.env.LITSHOP_PREVIEW_ROOT;
const assets=path.resolve(__dirname,'../../../ui/webview/dist');
test('canonical browser modules form a complete explicitly served closure',async()=>{
  const live=await LiveAssets.open(assets);
  try{
    const seen=new Set<string>(),pending=['browser.js'];
    while(pending.length){
      const name=pending.pop()!;if(seen.has(name))continue;seen.add(name);
      const asset=live.get('/'+name);assert(asset,`Missing canonical browser module: ${name}`);
      assert.equal(asset.type,'text/javascript; charset=utf-8');
      const source=asset.body.toString('utf8');
      for(const match of source.matchAll(/(?:from\s*|import\s*\(\s*|import\s*)['"]\.\/([a-zA-Z0-9_-]+\.js)['"]/g))pending.push(match[1]);
    }
    for(const name of ['browser-notifications.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','workbench-menu.js','browser-menubar.js','composer-popup.js'])assert(seen.has(name));
    // Shared Composer imports this contract in the combined native/read shell.
    assert.equal(live.get('/native-research-contract.js')?.type,'text/javascript; charset=utf-8');
    assert.equal(live.get('/package.json'),undefined);assert.equal(live.get('/../package.json'),undefined);
  }finally{await live.close();}
});
test('cold canonical asset closure fails if a required reachable module is missing',async()=>{
  // Disposable exact copy of the approved build. Never alter live preview
  // assets or use an arbitrary HTTP/request-supplied path.
  const scratch=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-preview-closure-')));
  try{
    const target=path.join(scratch,'dist');
    await cp(assets,target,{recursive:true});
    for(const name of ['workbench-menu.js','research-evidence-dialog.js']){
      const file=path.join(target,name);
      const bytes=await readFile(file);
      assert(bytes.length>0);
      await rm(file);
      await assert.rejects(LiveAssets.open(target),`Cold startup accepted missing ${name}`);
      await writeFile(file,bytes);
    }
    const repaired=await LiveAssets.open(target);
    try{assert(repaired.get('/workbench-menu.js'));assert(repaired.get('/research-evidence-dialog.js'));}
    finally{await repaired.close();}
  }finally{await rm(scratch,{recursive:true,force:true});}
});
test('managed strict port arguments honor loopback only and fail conflicts',()=>{
  assert.deepEqual(launchOptions(['--host','127.0.0.1','--port','3000','--strictPort'],{}),{port:3000});
  assert.deepEqual(launchOptions([],{PORT:'4174'}),{port:4174});assert.deepEqual(launchOptions(['--port','3000'],{PORT:'3000'}),{port:3000});
  for(const args of [['--host','0.0.0.0'],['--host','localhost'],['--port','0'],['--port','65536'],['--port','3000','--port','3000'],['--strictPort','--strictPort'],['--host'],['--unknown']])assert.throws(()=>launchOptions(args,{}));
  assert.throws(()=>launchOptions(['--port','3000'],{PORT:'4173'}));
  assert.deepEqual(launchOptions([],{PORT:'3000',LITSHOP_PREVIEW_ORIGIN:'http://127.0.0.1:4173'}),{port:3000,visibleOrigin:'http://127.0.0.1:4173'});
  for(const LITSHOP_PREVIEW_ORIGIN of ['https://127.0.0.1:4173','http://example.com:4173','http://127.0.0.1:4173/','http://127.0.0.2:4173','http://127.0.0.1:0','http://localhost:65536','http://localhost:4173@other.test'])assert.throws(()=>launchOptions([],{LITSHOP_PREVIEW_ORIGIN}));
});
test('explicit marked fixture is mandatory; invalid markers never start a daemon',async()=>{
  const fixture=await mkdtemp(path.join(os.tmpdir(),'litshop-preview-invalid-'));
  try{await mkdir(path.join(fixture,'library'));await assert.rejects(previewScope(fixture,'/unknown/litshopd'));
    await writeFile(path.join(fixture,'.litshop-preview.json'),JSON.stringify({version:1,purpose:'regular-user-library'}));await assert.rejects(previewScope(fixture,'/unknown/litshopd'));
  }finally{await rm(fixture,{recursive:true,force:true});}
});
function request(port:number,route:string,method='GET',headers:Record<string,string>={},data?:string){
  return new Promise<{status:number;headers:http.IncomingHttpHeaders;body:string}>((resolve,reject)=>{const req=http.request({hostname:'127.0.0.1',port,path:route,method,headers});req.on('response',res=>{const chunks:Buffer[]=[];res.on('data',v=>chunks.push(v));res.on('end',()=>resolve({status:res.statusCode!,headers:res.headers,body:Buffer.concat(chunks).toString('utf8')}));});req.on('error',reject);req.end(data);});
}
test('actual localhost bridge reads persisted daemon item and task projections; no write or foreign access',{skip:!(daemon&&root)},async()=>{
  const server=await openPreview({root:root!,daemon:daemon!,assets,port:0,locale:'en-US',visibleOrigin:'http://127.0.0.1:4173'});
  // Optional native fixture receipt is an assertion source only, never served.
  const receipt=await readFile(path.join(root!,'fixture_receipt.json'),'utf8').then(JSON.parse,()=>undefined);
  const journalReceipt=await readFile(path.join(root!,'fixture.json'),'utf8').then(JSON.parse,()=>undefined);
  const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
  const get=(route:string)=>request(port,'/api/preview/'+route,'GET',header);
  const post=(route:string,x:unknown)=>request(port,'/api/preview/'+route,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
  const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);assert.equal(r.headers['cache-control'],'no-store');assert.equal(r.headers['access-control-allow-origin'],undefined);assert(!r.body.includes(root!));return JSON.parse(r.body);};
  try{
    const page=await request(port,'/');assert.equal(page.status,200);assert(page.body.includes('browser.js'));assert(!page.body.includes('preview.js'));assert(page.headers['content-security-policy']?.includes("connect-src 'self'"));
    assert.equal((await request(port,'/preview.html')).status,404);assert.equal((await request(port,'/../package.json')).status,404);
    assert.equal((await request(port,'/api/preview/library')).status,403);
    assert.equal((await request(port,'/api/preview/library','GET',{...header,Host:'external.example'})).status,403);
    assert.equal((await request(port,'/api/preview/library','GET',{...header,Origin:'https://external.example'})).status,403);
    assert.equal((await request(port,'/','GET',{Host:'127.0.0.1:4173'})).status,200);
    assert.equal((await request(port,'/api/preview/library','GET',{...header,Host:'127.0.0.1:4173',Origin:'http://127.0.0.1:4173'})).status,200);
    assert.equal((await request(port,'/api/preview/clear','POST',{...header,Origin:'http://127.0.0.1:4173','Content-Type':'application/json'},'{"view":"library"}')).status,200);
    assert.equal((await request(port,'/api/preview/clear','POST',{...header,Origin:'http://127.0.0.1:4174','Content-Type':'application/json'},'{"view":"library"}')).status,403);
    assert.equal((await request(port,'/','GET',{Host:'127.0.0.1:4174'})).status,403);
    assert.equal((await request(port,'/','GET',{Host:'external.example','X-Forwarded-Host':'127.0.0.1:4173'})).status,403);
    assert.equal((await request(port,'/api/preview/library','GET',{...header,Host:'127.0.0.1:4173','Sec-Fetch-Site':'cross-site'})).status,403);
    assert.equal((await request(port,'/api/preview/library','GET',{...header,'Sec-Fetch-Site':'cross-site'})).status,403);
    assert.equal((await request(port,'/api/preview/library/select','POST',{...header,'Content-Type':'application/json'},'{}')).status,403);
    const caps=await ok(get('capabilities'));assert(caps.researchProgressEvents===undefined||caps.researchProgressEvents===true);assert.deepEqual(caps,{version:1,readOnly:true,library:true,libraryMetadataSearch:true,libraryPageRestore:true,researchProgress:true,researchTaskDetails:true,...(caps.researchProgressEvents===true?{researchProgressEvents:true}:{}),...(caps.researchCoordinatorProgress===true?{researchCoordinatorProgress:true}:{}),...(caps.researchCoordinatorHistory===true?{researchCoordinatorHistory:true}:{}),...(caps.researchTaskHistory===true?{researchTaskHistory:true}:{}),...(caps.researchProgressCoordinatorEvents===true?{researchProgressCoordinatorEvents:true}:{}),...(caps.sealedResearchResultList===true?{sealedResearchResultList:true}:{}),...(caps.researchHandoffHistory===true?{researchHandoffHistory:true}:{}),...(caps.researchBoardSignals===true?{researchBoardSignals:true}:{}),...(caps.researchEvidence===true?{researchEvidence:true}:{})});
    if(journalReceipt?.actualSchedulerOnly===true)assert.equal(caps.researchProgressEvents,true,'known native RPC75 fixture requires event capability');
    const listed=await ok(get('library'));assert(listed.items.length>0);if(receipt?.items)assert.deepEqual([...listed.items].map((i:any)=>i.id).sort(),receipt.items.map((i:any)=>i.id).sort());const item=receipt?.items?listed.items.find((i:any)=>i.id===receipt.items[0].id):listed.items[0];assert(item);assert.match(item.revision,/^\d+$/);assert(item.title);
    assert.equal((await post('library/select',{itemId:item.id,revision:(BigInt(item.revision)+1n).toString()})).status,409);
    assert.equal((await request(port,'/api/preview/library/select','POST',{...header,Origin:origin,'Content-Type':'application/json'},`{"itemId":"${item.id}","itemId":"${item.id}","revision":"${item.revision}"}`)).status,400);
    const detail=await ok(post('library/select',{itemId:item.id,revision:item.revision}));assert.equal(detail.type,'library.snapshot');assert.equal(detail.snapshot.detail.summary.title,item.title);assert.equal(detail.snapshot.detail.summary.revision,item.revision);assert.equal(detail.snapshot.canReviewMetadata,false);assert.equal(detail.snapshot.detail.editable,undefined);assert.equal(detail.snapshot.detail.manifestSha256,undefined);if(receipt?.items){assert.equal(detail.snapshot.detail.attachments,receipt.items[0].attachment_count);assert.equal(detail.snapshot.detail.notes,receipt.items[0].note_count);assert.equal(detail.snapshot.detail.doi,receipt.items[0].metadata.doi);}
    assert.equal((await post('library/commit',{itemId:item.id})).status,404);
    const research=await ok(get('research'));assert(research.projects.length>0);const projectId=receipt?.project_id??(journalReceipt?.actualSchedulerOnly===true?journalReceipt.projectId:undefined);const project=projectId?research.projects.find((p:any)=>p.id===projectId):research.projects[0];assert(project);
    assert.equal((await post('research/select',{projectId:project.id,generation:(BigInt(project.generation)+1n).toString()})).status,409);
    const selected=await ok(post('research/select',{projectId:project.id,generation:project.generation}));assert.equal(selected.type,'research.snapshot');const s=selected.snapshot;assert.equal(s.projectId,project.id);assert.equal(s.progress.projectTitle,project.name);assert.equal(s.progress.transcriptAvailable,false);assert(!s.canSend&&!s.canAttach);assert(s.progress.tasks.length>0);if(receipt){assert.equal(s.revision,receipt.schedule_revision);assert.equal(s.progress.tasks.length,receipt.task_count);assert.equal(s.todos.length,receipt.todo_count);assert.deepEqual(s.progress.taskCounts,receipt.task_progress);assert.deepEqual(s.progress.todoCounts,receipt.todo_progress);}
    const detailIds:string[]=[];
    for(const task of s.progress.tasks){const q={projectId:project.id,generation:project.generation,revision:s.revision,taskId:task.id,...(task.taskRevision?{taskRevision:task.taskRevision}:{})};
      const detail=await ok(post('research/task-details',q));assert.equal(detail.projectId,project.id);assert.equal(detail.taskId,task.id);assert.equal(detail.generation,project.generation);assert.equal(detail.revision,s.revision);assert(detail.total<=256);assert.equal(detail.hasMore,detail.todos.length<detail.total);assert(!('rawPrompt' in detail));assert(!('path' in detail));assert(!('messages' in detail));if(task.taskRevision)assert.equal(detail.taskRevision,task.taskRevision);detailIds.push(...detail.todos.map((t:any)=>t.id));
      assert.equal((await post('research/task-details',{...q,generation:(BigInt(project.generation)+1n).toString()})).status,409);assert.equal((await post('research/task-details',{...q,revision:s.revision+1})).status,409);assert.equal((await post('research/task-details',{...q,taskRevision:'18446744073709551615'})).status,409);assert.equal((await post('research/task-details',{...q,taskId:'11111111-1111-4111-8111-111111111111'})).status,409);assert.equal((await post('research/task-details',{...q,rawPrompt:'forbidden'})).status,400);
    }
    if(journalReceipt?.actualSchedulerOnly===true&&!journalReceipt.liveLocalFixture)assert.deepEqual(detailIds.sort(),[...journalReceipt.todoIds].sort(),'exact persisted TODO IDs across task scopes');
    // The existing held project event and explicit task-selection calls below
    // still work. A detail read, even stale/foreign, must never select a task.
    const eventRequest={projectId:project.id,generation:project.generation,revision:s.revision,afterSequence:'0'};
    if(caps.researchCoordinatorProgress===true){
      const coord=await ok(post('research/coordinator',{projectId:project.id,generation:project.generation,revision:s.revision}));
      assert.equal(coord.projectId,project.id);assert.equal(coord.generation,project.generation);assert.equal(coord.viewRevision,s.revision);
      assert.equal((await post('research/coordinator',{projectId:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',generation:project.generation,revision:s.revision})).status,409);
      assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:s.revision,rawPrompt:'forged'})).status,400);
      assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:s.revision+1})).status,409);
      if(journalReceipt?.actualSchedulerOnly===true)assert.equal(coord.main,undefined,'legacy fixture must not invent a main Coordinator');
    }else assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:s.revision})).status,503);
    if(caps.researchProgressEvents===true){
      assert.equal((await post('research/events',{...eventRequest,afterSequence:'1'})).status,409,'unknown first cursor');assert.equal((await post('research/events',{...eventRequest,generation:(BigInt(project.generation)+1n).toString()})).status,409,'stale generation');
      assert.equal((await post('research/events',{...eventRequest,projectId:'11111111-1111-4111-8111-111111111111'})).status,409,'foreign project');
      assert.equal((await post('research/events',{...eventRequest,afterSequence:'-1'})).status,400);
      assert.equal((await post('research/events',{...eventRequest,rawPrompt:'invalid'})).status,400);
      const batch=decodeBoardEventBatch(await ok(post('research/events',eventRequest)));assert(batch,'strict structural scheduler event projection');assert.equal(batch.projectId,project.id);assert.equal(batch.generation,project.generation);assert.equal(batch.revision,s.revision);assert.equal(batch.afterSequence,'0');assert.equal(new Set(batch.events.map(e=>e.sequence)).size,batch.events.length);
      if(journalReceipt?.actualSchedulerOnly===true&&!journalReceipt.liveLocalFixture){assert.equal(batch.events.length,journalReceipt.journalEventCount);assert.equal(batch.highWaterSequence,String(journalReceipt.scheduleHighWater));assert.equal(batch.historyGap,false);assert.deepEqual([...new Set(batch.events.map(e=>e.taskId))].sort(),[...journalReceipt.taskIds].sort());}
      const incremental=decodeBoardEventBatch(await ok(post('research/events',{...eventRequest,afterSequence:batch.highWaterSequence})));assert(incremental);assert.equal(incremental.highWaterSequence,batch.highWaterSequence);assert.equal(incremental.events.length,0,'no fabricated increment on frozen scope');
      if(BigInt(batch.highWaterSequence)<18446744073709551615n)assert.equal((await post('research/events',{...eventRequest,afterSequence:(BigInt(batch.highWaterSequence)+1n).toString()})).status,409);
    }else assert.equal((await post('research/events',eventRequest)).status,503,'legacy daemon without event capability');
    const task=s.progress.tasks[0];const chosen=await ok(post('research/task',{projectId:project.id,taskId:task.id,revision:s.revision}));assert.equal(chosen.snapshot.taskId,task.id);assert.equal(chosen.snapshot.taskTitle,task.title);assert.equal(chosen.snapshot.progress.selection,'task');assert(!chosen.snapshot.canSend);
    if(caps.researchProgressEvents===true)assert.equal((await post('research/events',eventRequest)).status,409,'task selection is not a reviewed project event scope');
    assert.equal((await post('research/task',{projectId:project.id,taskId:task.id,revision:s.revision})).status,409);assert.deepEqual(await ok(post('clear',{view:'research'})),{ok:true});
  }finally{await server.close();}
});

const sleep=(ms:number)=>new Promise<void>(resolve=>setTimeout(resolve,ms));
async function until<T>(read:()=>Promise<T>,ready:(v:T)=>boolean,timeout=20000){const deadline=Date.now()+timeout;while(Date.now()<deadline){const result=await read();if(ready(result))return result;await sleep(100);}throw Error('Asset update did not arrive');}
test('actual local hot reload: CSS-only and compiled JS publish atomically; same real research lease survives',{skip:!(daemon&&root)},async()=>{
  const scratch=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-hot-reload-test-')));
  const shared=path.resolve(__dirname,'../../../ui/webview');
  const compiler=path.resolve(__dirname,'../../vscode/node_modules/typescript/lib/tsc.js');
  for(const name of ['src','static','tsconfig.json','build.mjs','package.json','package-lock.json'])await cp(path.join(shared,name),path.join(scratch,name),{recursive:true});
  await symlink(path.join(shared,'node_modules'),path.join(scratch,'node_modules'),'junction');
  const events:boolean[]=[];
  const server=await openPreview({root:root!,daemon:daemon!,assets,port:0,watchSource:{root:scratch,compiler,onBuild:v=>events.push(v)}});
  const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
  const get=(name:string)=>request(port,'/api/preview/'+name,'GET',header);
  const post=(name:string,x:unknown)=>request(port,'/api/preview/'+name,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
  const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);return JSON.parse(r.body);};
  try{
    const initial=await ok(get('assets-version'));assert.match(initial.cssRevision,/^[a-f0-9]{64}$/);assert.match(initial.jsRevision,/^[a-f0-9]{64}$/);
    assert.equal((await request(port,'/api/preview/assets-version')).status,403);
    assert.equal((await request(port,'/browser.js?v='+initial.jsRevision)).status,404);assert.equal((await request(port,'/preview.css?v='+initial.cssRevision)).status,404);assert.equal((await request(port,'/browser.css?v=../x')).status,404);
    const receipt=await readFile(path.join(root!,'fixture_receipt.json'),'utf8').then(JSON.parse,()=>undefined);
    const list=await ok(get('research'));const row=receipt?.project_id?list.projects.find((p:any)=>p.id===receipt.project_id):list.projects[0];assert(row);
    const selected=await ok(post('research/select',{projectId:row.id,generation:row.generation}));assert(selected.snapshot.progress.tasks.length);
    const css=path.join(scratch,'static','browser.css'),cssSource=await readFile(css,'utf8');
    await writeFile(css,cssSource+'\n/* HOT_RELOAD_CSS_TEST */\n');
    const v2=await until(()=>ok(get('assets-version')),v=>v.cssRevision!==initial.cssRevision);assert.equal(v2.jsRevision,initial.jsRevision);
    const newCss=await request(port,'/browser.css?v='+v2.cssRevision);assert.equal(newCss.status,200);assert(newCss.body.includes('HOT_RELOAD_CSS_TEST'));
    const js=path.join(scratch,'src','browser.ts'),jsSource=await readFile(js,'utf8');
    await writeFile(js,jsSource+'\nexport const litshopHotReloadProof = "HOT_RELOAD_JS_TEST";\n');
    const v3=await until(()=>ok(get('assets-version')),v=>v.jsRevision!==v2.jsRevision);assert.equal(v3.cssRevision,v2.cssRevision);
    const newJs=await request(port,'/browser.js');assert.equal(newJs.status,200);assert(newJs.body.includes('HOT_RELOAD_JS_TEST'));
    const signalCount=events.length;await writeFile(js,jsSource+'\nexport const invalidSyntax = ;\n');
    await until(async()=>events.length,v=>v>signalCount);assert.equal(events.at(-1),false);assert.deepEqual(await ok(get('assets-version')),v3);assert.equal((await request(port,'/browser.js')).body,newJs.body);
    // The original issued held project view still accepts its exact task after
    // both source edits and the failed compile; daemon has not been restarted.
    const task=selected.snapshot.progress.tasks[0];const after=await ok(post('research/task',{projectId:row.id,taskId:task.id,revision:selected.snapshot.revision}));assert.equal(after.snapshot.taskId,task.id);
  }finally{await server.close();await rm(scratch,{recursive:true,force:true});}
});

// Independent completed main-actor fixture: optional, never used as frontend
// data. The producer's receipt is assertion-only, and no child was launched.
const coordinatorRoot=process.env.LITSHOP_PREVIEW_COORDINATOR_ROOT;
test('actual held main Coordinator, own TODO, five assignments and directed board provenance',{skip:!(daemon&&coordinatorRoot)},async()=>{
  const expected=JSON.parse(await readFile(path.join(coordinatorRoot!,'fixture.json'),'utf8'));
  assert(expected.syntheticTestOnly===true&&expected.actualLocalAcp===true&&expected.childrenDispatched===false);
  const historyEnabled=process.env.LITSHOP_PREVIEW_COORDINATOR_HISTORY==='1';const server=await openPreview({root:coordinatorRoot!,daemon:daemon!,assets,port:0,history:historyEnabled});const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
  const get=(name:string)=>request(port,'/api/preview/'+name,'GET',header);
  const post=(name:string,x:unknown)=>request(port,'/api/preview/'+name,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
  const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);assert(!r.body.includes(coordinatorRoot!));return JSON.parse(r.body)};
  try{
    const caps=await ok(get('capabilities'));assert.equal(caps.researchCoordinatorProgress,true);
    const projects=await ok(get('research'));const project=projects.projects.find((p:any)=>p.id===expected.projectId);assert(project);assert.equal(project.generation,String(expected.projectGeneration));
    const snapshot=(await ok(post('research/select',{projectId:project.id,generation:project.generation}))).snapshot;
    const coord=await ok(post('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision}));assert.equal(coord.projectId,project.id);assert.equal(coord.generation,project.generation);assert.equal(coord.viewRevision,snapshot.revision);
    assert.equal(coord.main.conversationId,expected.mainConversationId);assert.equal(coord.main.phase,expected.mainPhase);assert.equal(coord.main.title,expected.title);assert.equal(coord.main.summary,expected.summary);assert.deepEqual(coord.main.todoCounts,{done:expected.ownTodoCount,total:expected.ownTodoCount});
    assert.equal(coord.main.todos.length,expected.ownTodoCount);assert(coord.main.todos.every((t:any)=>t.status==='done'));assert.equal(coord.main.delegations.length,expected.childCount);assert(coord.main.delegations.every((d:any)=>d.sourceConversationId===expected.mainConversationId));assert.equal(coord.main.hasMoreDelegations,false);
    const tasks=snapshot.progress.tasks;assert.equal(tasks.length,expected.childCount);
    for(const e of expected.children){const t=tasks.find((t:any)=>t.id===e.id);assert(t);assert.equal(t.title,e.title);assert.equal(t.status,e.status);assert.deepEqual([...t.dependencies].sort(),[...e.dependencies].sort());assert.equal(t.actualAgent,undefined);assert(t.assignedRole);assert.equal(t.assignedRole.taskId,t.id)}
    assert.deepEqual(tasks.map((t:any)=>t.assignedRole.role).sort(),['executor','executor','reviewer','verifier','writer']);
    const {projectBoardProjection}=await import('../../../ui/webview/src/research-board-shell');const {layoutTopologyForViewport}=await import('../../../ui/webview/src/topology-layout');
    const board=projectBoardProjection(project,snapshot,coord)!;assert(board);assert.equal(board.nodes.length,expected.childCount+1);assert.equal(board.nodes.filter(n=>n.coordinator).length,1);assert.equal(board.nodes.find(n=>n.coordinator)?.task,undefined);assert.equal(board.edges.filter(e=>e.kind==='delegation').length,expected.childCount);assert.equal(board.edges.filter(e=>e.kind==='dependency').length,expected.children.reduce((n:number,e:any)=>n+e.dependencies.length,0));
    const graph=layoutTopologyForViewport({nodes:board.nodes.map((n,order)=>({id:n.id,width:256,height:176,order})),edges:board.edges,coordinatorId:board.coordinatorId},{width:798,height:533});assert.equal(graph.edges.filter(e=>e.routed).length,board.edges.length);assert.equal(graph.nodes.find(n=>n.id===board.coordinatorId)?.rank,-1);
    for(const name of ['copy','refresh','trash','chart']){const icon=await request(port,'/icons/'+name+'.svg');assert.equal(icon.status,200);assert(icon.body.includes('<svg'))}
    const {taskReference,taskHeaderMetrics}=await import('../../../ui/webview/src/research-view');
    const ref=taskReference({projectId:project.id,taskId:coord.main.conversationId,taskTitle:coord.main.title},coord);assert(ref&&ref.kind==='coordinator');assert.equal(ref.conversationId,expected.mainConversationId);assert.equal(ref.mainRevision,coord.main.revision);
    assert.equal(caps.researchCoordinatorHistory===true,historyEnabled);
    const historyQuery={projectId:project.id,generation:project.generation,revision:snapshot.revision,conversationId:coord.main.conversationId,mainRevision:coord.main.revision};
    if(historyEnabled){const history=await ok(post('research/coordinator-history',historyQuery));assert.equal(history.availability,'available');assert.equal(history.totalTurns,2);assert.equal(history.hasMore,false);assert.deepEqual(history.turns.map((t:any)=>[t.userText,t.assistantText]),[['Direct question','Direct answer without child'],['Organize research','Child pending independent review']]);assert(history.turns.every((t:any)=>t.metrics&&t.endedMs>=t.startedMs));const measured=taskHeaderMetrics({},history);assert(measured.usage.length>0);assert(measured.metrics.some(m=>m.label==='轮次'&&m.value==='2'));assert.match(measured.coverage??'',/2 \/ 2/);assert.equal((await post('research/coordinator-history',{...historyQuery,conversationId:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'})).status,409);assert.equal((await post('research/coordinator-history',{...historyQuery,archivePath:'/foreign'})).status,400);assert.equal((await post('research/coordinator-history',{...historyQuery,generation:(BigInt(project.generation)+1n).toString()})).status,409);}
    else assert.equal((await post('research/coordinator-history',historyQuery)).status,503);
    if(caps.researchProgressCoordinatorEvents===true){
      const {projectBoardEvents}=await import('../../../ui/webview/src/research-board-events');
      const events=await ok(post('research/events',{projectId:project.id,generation:project.generation,revision:snapshot.revision,afterSequence:'0'}));
      assert.equal(events.includesCoordinator,true);const mainRows=events.events.filter((e:any)=>e.kind>=15);assert.equal(mainRows.length,12);assert(mainRows.every((e:any)=>e.taskId===''&&e.coordinatorConversationId===expected.mainConversationId));
      assert.deepEqual(mainRows.map((e:any)=>e.kind).sort((a:number,b:number)=>a-b),[15,16,17,18,19,20,21,21,21,21,21,22]);
      assert.deepEqual(mainRows.filter((e:any)=>e.kind===21).map((e:any)=>e.childTaskId).sort(),expected.children.map((e:any)=>e.id).sort());
      assert.equal(mainRows.find((e:any)=>e.kind===20).coordinatorOwner,false);
      const stream=projectBoardEvents(events,board,'zh-CN')!;assert.equal(stream.filter(e=>e.sourceCoordinatorId===expected.mainConversationId).length,12);assert(stream.every(e=>!('sender' in e)));
      const next=await ok(post('research/events',{projectId:project.id,generation:project.generation,revision:snapshot.revision,afterSequence:events.highWaterSequence}));assert.equal(next.events.length,0);assert.equal(next.includesCoordinator,true);
    }
    assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision+1})).status,409);assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision,conversationId:expected.mainConversationId})).status,400);
    const detail=await ok(post('research/task',{projectId:project.id,taskId:tasks[0].id,revision:snapshot.revision}));assert.equal(detail.snapshot.taskId,tasks[0].id);assert.equal((await post('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision})).status,409);
  }finally{await server.close()}
});
const completedRoot=process.env.LITSHOP_PREVIEW_COMPLETED_TASK_ROOT;
test('actual reaped child title metadata becomes the visible graph title without rewriting authored task',{skip:!(daemon&&completedRoot)},async()=>{
 const expected=JSON.parse(await readFile(path.join(completedRoot!,'fixture.json'),'utf8'));assert(expected.syntheticTestOnly===true&&expected.actualLocalAcp===true&&expected.actualChildProcessesReaped===true);
 const server=await openPreview({root:completedRoot!,daemon:daemon!,assets,port:0,history:true});const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
 const get=(name:string)=>request(port,'/api/preview/'+name,'GET',header),post=(name:string,x:unknown)=>request(port,'/api/preview/'+name,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
 const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);return JSON.parse(r.body)};
 try{
  const projects=await ok(get('research')),project=projects.projects.find((p:any)=>p.id===expected.projectId);assert(project);
  const snapshot=(await ok(post('research/select',{projectId:project.id,generation:project.generation}))).snapshot;
  const main=await ok(post('research/coordinator',{projectId:project.id,generation:project.generation,revision:snapshot.revision}));
  const {projectBoardProjection}=await import('../../../ui/webview/src/research-board-shell');const {taskDisplayTitle}=await import('../../../ui/webview/src/contracts');const {boardCardPresentation}=await import('../../../ui/webview/src/research-board-graph');
  const expectPermanent=expected.permanentTitles===true||process.env.LITSHOP_PREVIEW_EXPECT_PERMANENT_TITLES==='1';
  const board=projectBoardProjection(project,snapshot,main)!;assert.equal(board.nodes.length,6);
  for(const e of expected.children){const task=snapshot.progress.tasks.find((t:any)=>t.id===e.id);assert(task);assert.equal(task.title,e.title);assert.equal(task.status,'completed');assert.equal(task.actualAgent.role,e.role);assert.equal(task.committedSummary.title,e.titleCommitted);assert.equal(task.permanentTitle,expectPermanent?e.titleCommitted:undefined);assert.equal(task.committedSummary.overview,e.summary);assert.equal(taskDisplayTitle(task.title,task.permanentTitle),expectPermanent?e.titleCommitted:e.title);assert.equal(board.nodes.find(n=>n.task?.id===e.id)?.title,expectPermanent?e.titleCommitted:e.title);assert.equal(task.execution.linkedPhysicalTurns,1);assert.equal(boardCardPresentation(task,board,'zh-CN').summary,e.summary)}
  const e=expected.children[0],detail=(await ok(post('research/task',{projectId:project.id,revision:snapshot.revision,taskId:e.id}))).snapshot;assert.equal(detail.taskTitle,e.title);assert.equal(taskDisplayTitle(detail.taskTitle,detail.progress.permanentTitle),expectPermanent?e.titleCommitted:e.title);
  const caps=await ok(get('capabilities'));if(process.env.LITSHOP_PREVIEW_REQUIRE_CHILD_HISTORY==='1')assert.equal(caps.researchTaskHistory,true);if(caps.researchTaskHistory===true){
    for(const child of expected.children){
      const scoped=(await ok(post('research/select',{projectId:project.id,generation:project.generation}))).snapshot;
      const selected=(await ok(post('research/task',{projectId:project.id,revision:scoped.revision,taskId:child.id}))).snapshot;
      const attempt=selected.progress.attempts.find((a:any)=>a.id===child.run);assert(attempt);
      const query={projectId:project.id,generation:project.generation,revision:selected.revision,taskId:child.id,attemptId:child.run};
      const history=await ok(post('research/task-history',query));assert.equal(history.availability,'available');assert.equal(history.totalTurns,1);assert.equal(history.turns.length,1);assert.equal(history.taskId,child.id);assert.equal(history.attemptId,child.run);assert.equal(history.turns[0].userText,'Validate method');if(expected.richWriter?.taskId===child.id){const actual=expected.richWriter;assert.equal(actual.run,child.run);assert.equal(createHash('sha256').update(history.turns[0].assistantText).digest('hex'),actual.reportSha256);assert.equal(Buffer.byteLength(history.turns[0].assistantText),actual.utf8Bytes);assert.equal(history.completion.toolName,'complete');assert.equal(history.completion.report,history.turns[0].assistantText);assert.equal(history.completion.duplicateTurnIndex,0);assert.deepEqual(history.completion.actualTiming,{startedMs:actual.completionTiming.startedMs,endedMs:actual.completionTiming.endedMs,elapsedMs:actual.completionTiming.elapsedMs});}else{assert(history.turns[0].assistantText.startsWith('SYNTHETIC-RESULT-'));}assert.equal(history.turns[0].outcome,'completed');assert(history.turns[0].metrics);assert.equal(history.hasMore,false);const {taskReference,taskHeaderMetrics}=await import('../../../ui/webview/src/research-view');const ref=taskReference(selected);assert(ref&&ref.kind==='task');assert.equal(ref.taskId,child.id);assert.equal(ref.title,expectPermanent?child.titleCommitted:child.title);assert.equal(ref.taskRevision,selected.progress.taskRevision);const m=taskHeaderMetrics(selected,history);assert(m.metrics.some(metric=>metric.label==='轮次'&&metric.value==='1'));
      const other=expected.children.find((x:any)=>x.id!==child.id);assert.equal((await post('research/task-history',{...query,attemptId:other.run})).status,409);assert.equal((await post('research/task-history',{...query,generation:(BigInt(project.generation)+1n).toString()})).status,409);assert.equal((await post('research/task-history',{...query,claimRevision:'1'})).status,400);
    }
  }

 }finally{await server.close()}
});

test('actual marked standalone preview creates one real catalog row, exposes no live send, survives daemon reopen',{skip:!daemon||process.platform==='win32'},async()=>{
  const base=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-standalone-preview-')));
  const fixture=path.join(base,'litshop-agent-session-fixture-'+randomUUID()), id=randomUUID();
  let preview:Awaited<ReturnType<typeof openPreview>>|undefined;
  try{
    // The compiled-in fixture builder creates isolated storage and never
    // connects to a real provider. No existing library is copied or modified.
    await new Promise<void>((resolve,reject)=>{
      const child=spawn(daemon!,['--synthetic-agent-owner','allow','--synthetic-agent-rpc-root',fixture],{stdio:['ignore','ignore','ignore'],shell:false});
      const timer=setTimeout(()=>child.kill(),20_000);
      child.once('error',e=>{clearTimeout(timer);reject(e)});
      child.once('exit',code=>{clearTimeout(timer);code===0?resolve():reject(Error('Synthetic fixture creation failed'))});
    });
    await writeFile(path.join(fixture,'.litshop-preview.json'),JSON.stringify({version:1,purpose:'litshop-dev-preview'}));await mkdir(path.join(fixture,'chats'));
    preview=await openPreview({root:fixture,daemon:daemon!,assets,port:0,independent:'create'});
    const get=(route:string)=>request(preview!.port,'/api/preview/'+route,'GET',{'X-Litshop-Preview':'1'});
    const post=(route:string,data:unknown)=>request(preview!.port,'/api/preview/'+route,'POST',{'X-Litshop-Preview':'1',Origin:'http://127.0.0.1:'+preview!.port,'Content-Type':'application/json'},JSON.stringify(data));
    let result=await get('capabilities');assert.equal(result.status,200);const caps=JSON.parse(result.body);assert.equal(caps.independentChatRead,true);assert.equal(caps.independentChatCreate,true);
    assert.equal((await request(preview.port,'/independent-chat-view.js')).status,200);assert.equal((await request(preview.port,'/native-task-port.js')).status,200);assert.equal((await request(preview.port,'/native-task-transport.js')).status,200);assert.equal((await request(preview.port,'/icons/chat.svg')).status,200);
    assert.deepEqual(JSON.parse((await get('chats')).body),{chats:[],hasMore:false});
    assert.equal((await post('chats/create',{chatId:id,path:'/forbidden'})).status,400);
    result=await post('chats/create',{chatId:id});assert.equal(result.status,200,result.body);const row=JSON.parse(result.body);assert.deepEqual(row,{id,title:'',revision:'1',messageCount:0,workspaceReady:true});
    assert.equal((await post('chats/create',{chatId:id})).body,result.body);
    const query={chatId:id,revision:row.revision,messageIndex:0,byteOffset:0};
    const history=await post('chats/read',query);assert.equal(history.status,200,history.body);assert.deepEqual(JSON.parse(history.body),{summary:row,chunks:[]});
    assert.equal((await post('chats/read',{...query,revision:'2'})).status,409);
    assert.equal((await post('chats/send',{chatId:id,text:'not admitted'})).status,404);
    await preview.close();preview=await openPreview({root:fixture,daemon:daemon!,assets,port:0,independent:'read'});
    assert.deepEqual(JSON.parse((await get('chats')).body),{chats:[row],hasMore:false});
    const readCaps=JSON.parse((await get('capabilities')).body);assert.equal(readCaps.independentChatRead,true);assert.equal(readCaps.independentChatCreate,undefined);
    assert.equal((await post('chats/create',{chatId:randomUUID()})).status,503);
  }finally{await preview?.close();await rm(base,{recursive:true,force:true});}
});

// Real, explicitly marked disposable preview root containing imported sealed
// results. No mock provider or production library can supply this fixture.
const sealedDaemon=process.env.LITSHOP_PREVIEW_SEALED_DAEMON,sealedRoot=process.env.LITSHOP_PREVIEW_SEALED_ROOT,sealedItem=process.env.LITSHOP_PREVIEW_SEALED_ITEM,sealedLookalike=process.env.LITSHOP_PREVIEW_SEALED_LOOKALIKE;
test('actual preview sealed-result root lists only verified seals and gates continuation and selection',{skip:!(sealedDaemon||sealedRoot||sealedItem||sealedLookalike)},async()=>{
 assert(sealedDaemon&&sealedRoot&&sealedItem&&sealedLookalike,'Incomplete sealed-result preview fixture');
 const server=await openPreview({root:sealedRoot,daemon:sealedDaemon,assets,port:0,locale:'en-US'}),port=server.port,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
 const get=(route:string)=>request(port,'/api/preview/'+route,'GET',header);
 const post=(route:string,x:unknown)=>request(port,'/api/preview/'+route,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
 const ok=async(response:ReturnType<typeof request>)=>{const r=await response;assert.equal(r.status,200,r.body);assert(!r.body.includes(sealedRoot));return JSON.parse(r.body)};
 try{
  const caps=await ok(get('capabilities'));assert(caps.readOnly&&caps.sealedResearchResultList);
  assert.equal((await request(port,'/api/preview/library/results')).status,403);
  assert.equal((await post('library/results/page',{token:randomUUID()})).status,409);
  let page=await ok(get('library/results')),seen:string[]=[],pageCount=0,selected=false;
  for(;;){
   assert(!JSON.stringify(page).includes(sealedLookalike));assert(page.examined<=12&&page.items.length+page.unverified<=page.examined);
   assert(!page.generation&&!page.afterId&&!page.cursor);
   for(const item of page.items){assert(!seen.includes(item.id));seen.push(item.id);if(item.id===sealedItem){const detail=await ok(post('library/select',{itemId:item.id,revision:item.revision}));assert(detail.snapshot.detail.researchResult);assert(!detail.snapshot.canReviewMetadata&&!detail.snapshot.detail.editable&&!detail.snapshot.detail.manifestSha256);selected=true}}
   assert.equal((await post('library/select',{itemId:sealedLookalike,revision:'1'})).status,409);
   pageCount++;if(!page.hasMore)break;assert(page.nextToken&&pageCount<16);
   const once=page.nextToken;page=await ok(post('library/results/page',{token:once}));assert.equal((await post('library/results/page',{token:once})).status,409);
  }
  assert(selected);assert.deepEqual(seen,[sealedItem]);if(process.env.LITSHOP_PREVIEW_SEALED_MUST_PAGE==='1')assert(pageCount>1);
  const first=await ok(get('library/results'));if(first.nextToken){await ok(get('library'));assert.equal((await post('library/results/page',{token:first.nextToken})).status,409);}
 }finally{await server.close()}
});

const ordinaryPagedRoot=process.env.LITSHOP_PREVIEW_PAGED_ROOT;
test('actual ordinary library page 65 and 129 can open exact detail, earlier pages and foreign/replayed continuations rejected',{skip:!(daemon&&ordinaryPagedRoot)},async()=>{
 const server=await openPreview({root:ordinaryPagedRoot!,daemon:daemon!,assets,port:0,locale:'en-US'});
 const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
 const get=(name:string)=>request(port,'/api/preview/'+name,'GET',header);
 const post=(name:string,x:unknown)=>request(port,'/api/preview/'+name,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
 const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);assert(!r.body.includes(ordinaryPagedRoot!));return JSON.parse(r.body)};
 const select=(item:any)=>post('library/select',{itemId:item.id,revision:item.revision});
 try{
  const first=await ok(get('library'));assert.equal(first.items.length,64);assert.equal(first.items[0].title,'Fixture literature 001');assert.equal(first.hasMore,true);assert.match(first.nextToken,/^[a-f0-9-]{36}$/);
  assert.equal((await post('library/page',{token:randomUUID()})).status,409);
  assert.equal((await post('library/page',{token:first.nextToken,cursor:{}})).status,400);
  const next=await ok(post('library/page',{token:first.nextToken}));assert.equal(next.items.length,64);assert.equal(next.items[0].title,'Fixture literature 065');assert.equal(next.hasMore,true);assert.notEqual(next.nextToken,first.nextToken);
  assert.equal((await select(first.items[0])).status,409);
  assert.equal((await post('library/page',{token:first.nextToken})).status,409);
  assert.equal((await post('library/results/page',{token:next.nextToken})).status,409);
  assert.deepEqual((await ok(select(next.items[0]))).snapshot.detail.summary,next.items[0]);
  assert.deepEqual((await ok(select(next.items[63]))).snapshot.detail.summary,next.items[63]);
  const last=await ok(post('library/page',{token:next.nextToken}));assert.equal(last.items.length,2);assert.equal(last.items[0].title,'Fixture literature 129');assert.equal(last.hasMore,false);assert.equal(last.nextToken,undefined);
  assert.deepEqual((await ok(select(last.items[0]))).snapshot.detail.summary,last.items[0]);
  const reopened=await ok(post('library/restore',{token:last.restoreToken}));assert.deepEqual(reopened.items,last.items);assert.equal(reopened.query,undefined);assert.notEqual(reopened.restoreToken,last.restoreToken);
  assert.deepEqual((await ok(select(reopened.items[0]))).snapshot.detail.summary,last.items[0]);
  assert.equal((await post('library/restore',{token:last.restoreToken})).status,409);
  assert.equal(new Set([...first.items,...next.items,...last.items].map(i=>i.id)).size,130);
  assert.equal((await post('library/page',{token:next.nextToken})).status,409);
  const reset=await ok(get('library'));assert.deepEqual(reset.items,first.items);assert.notEqual(reset.nextToken,first.nextToken);
  assert.deepEqual(await ok(post('clear',{view:'library'})),{ok:true});
  assert.equal((await post('library/page',{token:reset.nextToken})).status,409);assert.equal((await post('library/restore',{token:reset.restoreToken})).status,409);
 }finally{await server.close()}
});

test('actual scoped metadata search finds beyond first page; result paging, reset and exact selection retain real authority',{skip:!(daemon&&ordinaryPagedRoot)},async()=>{
 const server=await openPreview({root:ordinaryPagedRoot!,daemon:daemon!,assets,port:0,locale:'en-US'});
 const {port}=server,origin='http://127.0.0.1:'+port,header={'X-Litshop-Preview':'1'};
 const get=(name:string)=>request(port,'/api/preview/'+name,'GET',header);
 const post=(name:string,x:unknown)=>request(port,'/api/preview/'+name,'POST',{...header,Origin:origin,'Content-Type':'application/json'},JSON.stringify(x));
 const ok=async(p:Promise<Awaited<ReturnType<typeof request>>>)=>{const r=await p;assert.equal(r.status,200,r.body);assert(!r.body.includes(ordinaryPagedRoot!));return JSON.parse(r.body)};
 const select=(item:any)=>post('library/select',{itemId:item.id,revision:item.revision});
 try{
  assert.equal((await ok(get('capabilities'))).libraryMetadataSearch,true);
  const initial=await ok(get('library'));assert(initial.nextToken);assert(!initial.items.some((i:any)=>i.title==='Fixture literature 129'));
  const narrow=await ok(post('library/search',{query:'Fixture literature 129'}));assert.equal(narrow.query,'Fixture literature 129');assert.equal(narrow.items.length,1);assert.equal(narrow.items[0].title,'Fixture literature 129');assert.equal(narrow.hasMore,false);assert.equal((await select(initial.items[0])).status,409);assert.equal((await post('library/page',{token:initial.nextToken})).status,409);
  assert.deepEqual((await ok(select(narrow.items[0]))).snapshot.detail.summary,narrow.items[0]);
  // Full JS reload can carry only the current opaque anchor and selected
  // identity, never query text, prior continuation, or saved revision.
  assert.equal((await post('library/restore',{token:initial.restoreToken})).status,409);
  const restored=await ok(post('library/restore',{token:narrow.restoreToken}));
  assert.equal(restored.query,narrow.query);assert.deepEqual(restored.items,narrow.items);assert.notEqual(restored.restoreToken,narrow.restoreToken);
  assert.equal((await post('library/restore',{token:narrow.restoreToken})).status,409);
  assert.deepEqual((await ok(select(restored.items[0]))).snapshot.detail.summary,narrow.items[0]);
  for(const q of ['', ' ', ' padded ', 'x\0y', '中'.repeat(1366)])assert.equal((await post('library/search',{query:q})).status,400);
  assert.equal((await post('library/search',{query:'Fixture',path:'/private'})).status,400);
  const first=await ok(post('library/search',{query:'Fixture literature'}));assert.equal(first.items.length,64);assert.equal(first.query,'Fixture literature');assert(first.nextToken);
  const second=await ok(post('library/page',{token:first.nextToken}));assert.equal(second.query,first.query);assert.equal(second.items[0].title,'Fixture literature 065');assert.equal(second.items.length,64);
  assert.equal((await post('library/page',{token:first.nextToken})).status,409);
  const last=await ok(post('library/page',{token:second.nextToken}));assert.equal(last.query,first.query);assert.equal(last.items.length,2);assert.deepEqual(last.items[0],narrow.items[0]);assert.equal(last.hasMore,false);
  const lastRestored=await ok(post('library/restore',{token:last.restoreToken}));assert.equal(lastRestored.query,last.query);assert.deepEqual(lastRestored.items,last.items);
  assert.deepEqual((await ok(select(lastRestored.items[0]))).snapshot.detail.summary,last.items[0]);
  assert.equal((await post('library/restore',{token:last.restoreToken})).status,409);
  assert.equal((await post('library/restore',{token:lastRestored.restoreToken,query:'injection'})).status,400);
  const absent=await ok(post('library/search',{query:'不存在的文献'}));assert.match(absent.restoreToken,/^[a-f0-9-]{36}$/);assert.deepEqual({...absent,restoreToken:undefined},{items:[],hasMore:false,query:'不存在的文献',restoreToken:undefined});assert.equal((await select(last.items[0])).status,409);
  const reset=await ok(get('library'));assert.equal(reset.query,undefined);assert.deepEqual(reset.items,initial.items);assert.equal((await post('library/restore',{token:absent.restoreToken})).status,409);
 }finally{await server.close()}
});

test('actual browser adapter reopens same search and ordinary page-three after new client instance',{skip:!(daemon&&ordinaryPagedRoot)},async()=>{
 const server=await openPreview({root:ordinaryPagedRoot!,daemon:daemon!,assets,port:0,locale:'en-US'});
 const origin='http://127.0.0.1:'+server.port;
 const transport:typeof fetch=(url,init)=>fetch(origin+String(url),{...init,headers:{...init?.headers,Origin:origin}});
 const client=async()=>{const host=new BrowserReadHost(transport);assert.equal((await host.capabilities()).libraryPageRestore,true);return host};
 try{
  let host=await client();
  const search=await host.library(undefined,undefined,'Fixture literature 129'),row=search.items[0]!;
  assert.equal(row.title,'Fixture literature 129');assert(search.restoreToken);
  assert.equal((await host.selectItem(row)).type,'library.snapshot');
  const persisted=JSON.stringify(parsePreviewSelection({mode:'library',itemId:row.id,restoreToken:search.restoreToken}));
  assert(!persisted.includes(search.query!));assert.deepEqual(Object.keys(JSON.parse(persisted)).sort(),['itemId','mode','restoreToken']);
  const saved=parsePreviewSelection(JSON.parse(persisted));assert(saved?.mode==='library'&&saved.restoreToken);
  host=await client();const restored=await host.restoreLibrary(saved.restoreToken);assert.equal(restored.query,search.query);
  const selected=restored.items.find(x=>x.id===saved.itemId);assert(selected);assert.deepEqual(selected,row);assert.equal((await host.selectItem(selected)).type,'library.snapshot');
  await assert.rejects(()=>host.restoreLibrary(saved.restoreToken!));
  let page=await host.library();page=await host.library(undefined,page.nextToken);page=await host.library(undefined,page.nextToken);assert.equal(page.items[0]!.id,row.id);assert(page.restoreToken);
  host=await client();const again=await host.restoreLibrary(page.restoreToken);assert.deepEqual(again.items,page.items);assert.equal(again.query,undefined);
  const message=await host.selectItem(again.items[0]!);assert(message.type==='library.snapshot'&&message.snapshot.detail?.summary.id===row.id);
  await host.clear('library');await assert.rejects(()=>host.restoreLibrary(again.restoreToken!));
 }finally{await server.close()}
});

test('standalone DOI wrappers produce the same literal search without general URL coercion',()=>{
 const valid=[
  ['https://doi.org/10.1234/ABC','10.1234/abc'],
  ['https://DX.DOI.ORG/10.1000%2FTEST%28A%29?via=ref','10.1000/test(a)'],
  ['DOI: 10.1234/ABC.','10.1234/abc.'],
  ['<urn:doi:10.1234/A;>','10.1234/a;'],
  ['http://doi.org/10.1234/%E4%B8%AD#page','10.1234/中'],
  ['https://doi.org/10.1234/a%3Fb','10.1234/a?b'],
 ];
 for(const [input,output] of valid)assert.equal(metadataLookupQuery(input!),output);
 for(const input of ['中文检索样例甲','10.1234/ABC','https://evil.example/10.1234/x','https://doi.org.evil/10.1234/x','doi:10.123/x','https://doi.org/10.1234/%ZZ','https://doi.org/10.1234/%FF','doi:10.1234/','doi:10.1234/a and other text','https://doi.org/10.1234/%20x','https://doi.org/10.1234/%00x','doi:10.1234/'+ '中'.repeat(400)])assert.equal(metadataLookupQuery(input),input);
});
const cli=process.env.LITSHOP_PREVIEW_CLI;
test('actual WebView metadata search accepts pasted DOI resolver and prefix, retains original query and exact scoped selection',{skip:!(daemon&&cli)},async()=>{
 const fixture=await mkdtemp(path.join(os.tmpdir(),'litshop-preview-doi-'));
 const library=path.join(fixture,'library'),config=path.join(fixture,'config');
 let server:Awaited<ReturnType<typeof openPreview>>|undefined;
 try{
  await mkdir(library);await mkdir(config);await writeFile(path.join(fixture,'.litshop-preview.json'),JSON.stringify({version:1,purpose:'litshop-dev-preview'}));
  const env={...process.env,XDG_CONFIG_HOME:config};
  const invoke=(args:string[])=>execFileSync(cli!,[...args,'--library',library],{env,encoding:'utf8',timeout:30000});
  invoke(['init']);
  const seed=async(title:string,doi:string)=>{
   const id=invoke(['new',title!]).trim(),patch=path.join(fixture,'patch.json'),preview=path.join(fixture,'preview.json');
   await writeFile(patch,JSON.stringify({doi}));
   const plan=invoke(['metadata-preview',patch,id]);const parsed=JSON.parse(plan);assert.equal(parsed[0].before.url,null);assert.equal(parsed[0].after.doi,doi);
   await writeFile(preview,plan);const result=JSON.parse(invoke(['metadata-apply','--confirm',preview]));assert.deepEqual(result.changed,[id]);
  };
  await seed('中文检索样例甲','10.1234/litshop-fixture');await seed('中文检索样例乙','10.1234/litshop-fixture-extended');
  for(let i=1;i<=65;i++)await seed('DOI page '+String(i).padStart(3,'0'),'10.9876/paged-'+String(i).padStart(3,'0'));
  server=await openPreview({root:fixture,daemon:daemon!,assets,port:0,locale:'zh-CN'});
  const origin='http://127.0.0.1:'+server.port;
  const transport:typeof fetch=(url,init)=>fetch(origin+String(url),{...init,headers:{...init?.headers,Origin:origin}});
  const host=new BrowserReadHost(transport);await host.capabilities();
  const chinese=await host.library(undefined,undefined,'中文检索样例甲');assert.deepEqual(chinese.items.map(x=>x.title),['中文检索样例甲']);
  const bare=await host.library(undefined,undefined,'10.1234/litshop-fixture');assert.equal(bare.items.length,2);
  const reference=bare.items.find(x=>x.title==='中文检索样例甲');assert(reference);
  for(const query of ['https://doi.org/10.1234/litshop-fixture','DOI:10.1234/litshop-fixture','https://DX.DOI.ORG/10.1234%2Flitshop-fixture?via=ref']){
   const restoredQuery=await host.library(undefined,undefined,query);assert.equal(restoredQuery.query,query);
   // Metadata search returns candidates; the near suffix is not an exact identity.
   assert.deepEqual(restoredQuery.items,bare.items);assert(restoredQuery.restoreToken);
   const reload=await host.restoreLibrary(restoredQuery.restoreToken);assert.equal(reload.query,query);assert.deepEqual(reload.items,bare.items);
   await assert.rejects(()=>host.restoreLibrary(restoredQuery.restoreToken!));
   const item=reload.items.find(x=>x.id===reference.id);assert(item);const message=await host.selectItem(item);
   assert(message.type==='library.snapshot'&&message.snapshot.detail?.summary.id===reference.id);
  }
  const foreign=await host.library(undefined,undefined,'https://evil.example/10.1234/litshop-fixture');assert.equal(foreign.items.length,0);
  const extended=await host.library(undefined,undefined,'https://doi.org/10.1234/litshop-fixture-extended');assert.deepEqual(extended.items.map(x=>x.title),['中文检索样例乙']);
  const pagingQuery='https://doi.org/10.9876/paged';
  const first=await host.library(undefined,undefined,pagingQuery);assert.equal(first.query,pagingQuery);assert.equal(first.items.length,64);assert(first.nextToken);
  const last=await host.library(undefined,first.nextToken,pagingQuery);assert.equal(last.query,pagingQuery);assert.deepEqual(last.items.map(x=>x.title),['DOI page 065']);
  assert(last.restoreToken);const reopened=await host.restoreLibrary(last.restoreToken);assert.equal(reopened.query,pagingQuery);assert.deepEqual(reopened.items,last.items);
  await assert.rejects(()=>host.library(undefined,first.nextToken,pagingQuery));await assert.rejects(()=>host.restoreLibrary(last.restoreToken!));
  assert.equal((await host.library()).query,undefined);
 }finally{await server?.close();await rm(fixture,{recursive:true,force:true})}
});

const identifierRustc=process.env.LITSHOP_PREVIEW_RUSTC;
test('browser DOI wrapper adapter agrees with the existing actual Rust identifier parser',{skip:!identifierRustc},async()=>{
 const fixture=await mkdtemp(path.join(os.tmpdir(),'litshop-doi-oracle-'));
 try{
  const module=path.resolve(__dirname,'../../../crates/litshop-core/src/identifier.rs');
  const source=path.join(fixture,'oracle.rs'),binary=path.join(fixture,process.platform==='win32'?'oracle.exe':'oracle');
  await writeFile(source,'#[path='+JSON.stringify(module)+'] mod identifier;\n'+
   'use std::io::{self, BufRead}; fn main(){for line in io::stdin().lock().lines(){let s=line.unwrap();match identifier::normalize_doi(&s){Some(x)=>println!("S:{x}"),None=>println!("N:")}}}');
  execFileSync(identifierRustc!,['--edition=2021','-Awarnings',source,'-o',binary],{timeout:30000});
  const wrappers=['DOI:','urn:doi:','https://doi.org/','http://DX.DOI.ORG/','<','doi: https://doi.org/'];
  const samples=['10.1234/ABC','10.1234/ABC.','10.1234/a;b','10.1234/a%2Fb','10.1234/中😀','10.1234/中%F0%9F%98%80','10.1234/a%3Fb','10.1234/A?x=1','10.1234/%00','10.1234/%FF','10.1234/%ZZ','10.123/x','10..1234/x','10.1234./x','10.1.23/x','10.1234/','10.1234/a b','10.1234/a\u0085b','10.1234/'+ '中'.repeat(340)];
  const inputs=wrappers.flatMap(w=>samples.map(s=>w+s+(w==='<'?'>':'')));
  const result=execFileSync(binary,{input:inputs.join('\n')+'\n',encoding:'utf8',timeout:30000}).trimEnd().split('\n');assert.equal(result.length,inputs.length);
  for(let i=0;i<inputs.length;i++){const r=result[i]!;assert.equal(metadataLookupQuery(inputs[i]!),r.startsWith('S:')?r.slice(2):inputs[i],inputs[i]);}
 }finally{await rm(fixture,{recursive:true,force:true})}
});

test('Angular library migration assets are explicitly opted in and do not widen preview authority', {skip:!(daemon&&ordinaryPagedRoot&&process.env.LITSHOP_ANGULAR_ASSETS)}, async()=>{
 const angular=process.env.LITSHOP_ANGULAR_ASSETS!;
 const denied=await openPreview({root:ordinaryPagedRoot!,daemon:daemon!,assets,port:0});
 try { assert.equal((await request(denied.port,'/angular/')).status,404); }
 finally { await denied.close(); }
 const server=await openPreview({root:ordinaryPagedRoot!,daemon:daemon!,assets,port:0,angularAssets:angular});
 try {
  const home=await request(server.port,'/');assert.equal(home.status,302);assert.equal(home.headers.location,'/angular/');
  assert.equal((await request(server.port,'/browser.js')).status,404);
  const entry=await request(server.port,'/angular/');
  assert.equal(entry.status,200);assert(entry.body.includes('content="read-only-library-preview"'));
  assert(entry.headers['content-security-policy']?.includes("frame-ancestors 'none'"));
  const chunks=(await readdir(angular)).filter(name=>/^chunk-[A-Z0-9]{6,32}\.js$/.test(name));
  assert(chunks.length>0,'Actual Angular workbench lazily loads feature components');
  const cssMedia=(await readdir(path.join(angular,'media'))).map(name=>'media/'+name);
  assert.equal(cssMedia.length,6);
  for(const name of ['main.js','styles.css','icons/lit-unit.svg',...chunks,...cssMedia]){
   const response=await request(server.port,'/angular/'+name);
   assert.equal(response.status,200);
   assert.equal(response.body,(await readFile(path.join(angular,name))).toString('utf8'));
  }
  for(const name of ['package.json','../main.js','main.js.map','index.html?other=1'])assert.equal((await request(server.port,'/angular/'+name)).status,404);
  assert.equal((await request(server.port,'/angular/', 'GET', {Origin:'https://foreign.invalid'})).status,403);
  const header={'X-Litshop-Preview':'1'};
  const result=await request(server.port,'/api/preview/capabilities','GET',header);
  assert.equal(result.status,200);assert.equal(JSON.parse(result.body).readOnly,true);
  assert.equal((await request(server.port,'/api/preview/library/modify','POST',{...header,Origin:'http://127.0.0.1:'+server.port,'Content-Type':'application/json'},'{}')).status,404);
 }finally{await server.close();}
});


test('actual Angular AOT watch refresh publishes only a complete validated asset closure',{skip:!process.env.LITSHOP_ANGULAR_ASSETS},async()=>{
 const directory=await mkdtemp(path.join(os.tmpdir(),'litshop-angular-live-'));
 try{
  const root=path.join(directory,'build');await cp(process.env.LITSHOP_ANGULAR_ASSETS!,root,{recursive:true});
  const live=await LiveAngularAssets.open(root),original=live.version;
  const originalCss=(await readFile(path.join(root,'styles.css'))).toString('utf8');
  const originalJs=(await readFile(path.join(root,'main.js'))).toString('utf8');
  await live.refresh();assert.deepEqual(live.version,original);
  // A missing chunk is a real partial AOT emission: never publish its new entry.
  await writeFile(path.join(root,'main.js'),originalJs+'\nimport("./chunk-NOTFOUND.js");');
  await live.refresh();assert.deepEqual(live.version,original);assert.equal(live.get('/angular/main.js')?.body.toString('utf8'),originalJs);
  await writeFile(path.join(root,'main.js'),originalJs);
  const updated=originalCss+'\n/* verified AOT watch revision */';
  await writeFile(path.join(root,'styles.css'),updated);
  await Promise.all([live.refresh(),live.refresh()]);
  assert.equal(live.version.jsRevision,original.jsRevision);assert.notEqual(live.version.cssRevision,original.cssRevision);
  assert.equal(live.get('/angular/styles.css')?.body.toString('utf8'),updated);
 }finally{await rm(directory,{recursive:true,force:true});}
});
