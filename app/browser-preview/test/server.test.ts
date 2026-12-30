import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,rm,readFile,cp,realpath} from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import http from 'node:http';
import {openPreview,previewScope} from '../src/server';
import {launchOptions} from '../src/launch_options';
import {decodeBoardEventBatch} from '../../../ui/webview/src/research-board-events';
const daemon=process.env.LITSHOP_PREVIEW_DAEMON,root=process.env.LITSHOP_PREVIEW_ROOT;
const assets=path.resolve(__dirname,'../../../ui/webview/dist');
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
    const caps=await ok(get('capabilities'));assert(caps.researchProgressEvents===undefined||caps.researchProgressEvents===true);assert.deepEqual(caps,{version:1,readOnly:true,library:true,researchProgress:true,...(caps.researchProgressEvents===true?{researchProgressEvents:true}:{})});
    if(journalReceipt?.actualSchedulerOnly===true)assert.equal(caps.researchProgressEvents,true,'known native RPC75 fixture requires event capability');
    const listed=await ok(get('library'));assert(listed.items.length>0);if(receipt?.items)assert.deepEqual([...listed.items].map((i:any)=>i.id).sort(),receipt.items.map((i:any)=>i.id).sort());const item=receipt?.items?listed.items.find((i:any)=>i.id===receipt.items[0].id):listed.items[0];assert(item);assert.match(item.revision,/^\d+$/);assert(item.title);
    assert.equal((await post('library/select',{itemId:item.id,revision:(BigInt(item.revision)+1n).toString()})).status,409);
    assert.equal((await request(port,'/api/preview/library/select','POST',{...header,Origin:origin,'Content-Type':'application/json'},`{"itemId":"${item.id}","itemId":"${item.id}","revision":"${item.revision}"}`)).status,400);
    const detail=await ok(post('library/select',{itemId:item.id,revision:item.revision}));assert.equal(detail.type,'library.snapshot');assert.equal(detail.snapshot.detail.summary.title,item.title);assert.equal(detail.snapshot.detail.summary.revision,item.revision);assert.equal(detail.snapshot.canReviewMetadata,false);assert.equal(detail.snapshot.detail.editable,undefined);assert.equal(detail.snapshot.detail.manifestSha256,undefined);if(receipt?.items){assert.equal(detail.snapshot.detail.attachments,receipt.items[0].attachment_count);assert.equal(detail.snapshot.detail.notes,receipt.items[0].note_count);assert.equal(detail.snapshot.detail.doi,receipt.items[0].metadata.doi);}
    assert.equal((await post('library/commit',{itemId:item.id})).status,404);
    const research=await ok(get('research'));assert(research.projects.length>0);const projectId=receipt?.project_id??(journalReceipt?.actualSchedulerOnly===true?journalReceipt.projectId:undefined);const project=projectId?research.projects.find((p:any)=>p.id===projectId):research.projects[0];assert(project);
    assert.equal((await post('research/select',{projectId:project.id,generation:(BigInt(project.generation)+1n).toString()})).status,409);
    const selected=await ok(post('research/select',{projectId:project.id,generation:project.generation}));assert.equal(selected.type,'research.snapshot');const s=selected.snapshot;assert.equal(s.projectId,project.id);assert.equal(s.progress.projectTitle,project.name);assert.equal(s.progress.transcriptAvailable,false);assert(!s.canSend&&!s.canAttach);assert(s.progress.tasks.length>0);if(receipt){assert.equal(s.revision,receipt.schedule_revision);assert.equal(s.progress.tasks.length,receipt.task_count);assert.equal(s.todos.length,receipt.todo_count);assert.deepEqual(s.progress.taskCounts,receipt.task_progress);assert.deepEqual(s.progress.todoCounts,receipt.todo_progress);}
    const eventRequest={projectId:project.id,revision:s.revision,afterSequence:'0'};
    if(caps.researchProgressEvents===true){
      assert.equal((await post('research/events',{...eventRequest,afterSequence:'1'})).status,409,'unknown first cursor');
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
  for(const name of ['src','static','tsconfig.json'])await cp(path.join(shared,name),path.join(scratch,name),{recursive:true});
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
