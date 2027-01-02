import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,realpath,rm,readdir,writeFile,readFile,mkdir,lstat} from 'node:fs/promises';
import {randomUUID} from 'node:crypto';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import {create} from '@bufbuild/protobuf';
import {SyntheticAgentStatusSchema,SyntheticAgentTurnSchema,SyntheticAgentPhase as Phase} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeSyntheticControl,decodeSyntheticView,syntheticIntent,type SyntheticAgentView,type SyntheticControl} from '../../../ui/webview/src/synthetic-agent-contract';
import {syntheticAgentProjection} from '../../vscode/src/synthetic_agent_session_model';
import {validateSyntheticStatus,verifySyntheticLaunch} from '../../vscode/src/synthetic_agent_client';
import {openSyntheticAgentPreview,loadSyntheticPreviewAssets} from '../src/synthetic_agent_server';
import {openPreview} from '../src/server';
const daemon=process.env.LITSHOP_TEST_SYNTHETIC_DAEMON,assets=path.resolve(__dirname,'../../../ui/webview/dist');
const id=()=>randomUUID();
test('typed synthetic status binds all identities and exposes only actual capability and history',()=>{
 const owner=id(),s=create(SyntheticAgentStatusSchema,{ownerSession:owner,viewId:id(),projectId:id(),projectGeneration:2n,profileId:id(),profileName:'Synthetic ACP peer (not a model)',phase:Phase.DISCONNECTED,runtimeRevision:0n});
 validateSyntheticStatus(s,owner);const v=syntheticAgentProjection(s,1);assert.equal(v.snapshot.taskId,owner);assert.equal(v.snapshot.canSend,false);assert.equal(v.snapshot.agents?.selectable,true);assert.equal(v.snapshot.stats,undefined);
 assert.equal(v.snapshot.models,undefined);assert.equal(v.snapshot.policy,undefined);
 const i={version:1 as const,type:'research.intent' as const,projectId:v.snapshot.projectId,taskId:v.snapshot.taskId,expectedRevision:1,requestId:'webview-1',command:{kind:'choose' as const,field:'agent' as const,id:s.profileId}};
 assert.equal(syntheticIntent(v,i)?.operation,'connect');assert.equal(syntheticIntent(v,{...i,command:{...i.command,id:id()}}),undefined);
 for(const spoof of [{...v,snapshot:{...v.snapshot,policy:{mode:'scoped_auto',rows:[]}}},{...v,snapshot:{...v.snapshot,stats:{rounds:0,quotaRemainingPercent:100}}},{...v,snapshot:{...v.snapshot,canSend:true}},{...v,session:{...v.session,projectId:id()}}])assert.equal(decodeSyntheticView(spoof),undefined);
 const actor=id(),epoch=id(),ready=create(SyntheticAgentStatusSchema,{...s,viewId:id(),phase:Phase.READY,conversationId:actor,sessionEpoch:epoch,runtimeRevision:3n,completedTurn:1n,canSend:true,history:[create(SyntheticAgentTurnSchema,{turn:1n,userText:'hello',agentText:'[Synthetic ACP fixture] hello',stopReason:'end_turn'})]});
 validateSyntheticStatus(ready,owner,s);
 assert.throws(()=>validateSyntheticStatus({...ready,projectId:id()},owner,s));
 const next=syntheticAgentProjection(ready,2);assert.equal(next.snapshot.taskId,actor);assert.equal(next.snapshot.agents?.selectable,false);assert.equal(next.snapshot.stats?.rounds,1);assert.deepEqual(next.snapshot.messages.map(m=>m.text),['hello','[Synthetic ACP fixture] hello']);
 const send={session:next.session,viewRevision:2,requestId:'webview-2',operation:'send',text:'正常合成输入'};
 assert.ok(decodeSyntheticControl(send));for(const bad of [{...send,operation:'execute'},{...send,filePath:'/tmp/out'},{...send,text:'测'.repeat(1366)},{...send,session:{...send.session,ownerSession:'invalid'}}])assert.equal(decodeSyntheticControl(bad),undefined);
});
test('Synthetic preview loads the exact complete ESM asset closure without unrelated files',async()=>{
 const loaded=await loadSyntheticPreviewAssets(assets),seen=new Set<string>(),pending=['synthetic-agent-preview.js'];
 while(pending.length){const name=pending.pop()!;if(seen.has(name))continue;seen.add(name);
  const asset=loaded.get('/'+name);assert(asset,'Missing module '+name);assert.equal(asset.type,'text/javascript; charset=utf-8');
  for(const match of asset.bytes.toString('utf8').matchAll(/(?:from|import)\s*['"]\.\/([A-Za-z0-9_-]+\.js)['"]/g))pending.push(match[1]);
 }
 assert(seen.has('composer-popup.js')&&seen.has('research-evidence-dialog.js'));assert(!loaded.has('/package.json')&&!loaded.has('/browser.js'));
});
function request(port:number,route:string,method='GET',headers:Record<string,string>={},data?:string){
 return new Promise<{status:number;headers:http.IncomingHttpHeaders;body:string}>((resolve,reject)=>{const req=http.request({hostname:'127.0.0.1',port,path:route,method,headers},res=>{const chunks:Buffer[]=[];res.on('data',b=>chunks.push(b));res.on('end',()=>resolve({status:res.statusCode!,headers:res.headers,body:Buffer.concat(chunks).toString('utf8')}))});req.on('error',reject);req.end(data)})
}
const pause=(ms:number)=>new Promise(r=>setTimeout(r,ms));
test('actual typed synthetic daemon via exact authenticated loopback: connect, stream, history, pause, close, ordinary read-only fence',{skip:!daemon,timeout:60000},async()=>{
 const parent=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-synthetic-http-test-'))),fixtureRoot=path.join(parent,'litshop-agent-session-fixture-'+id());
 const executable=await realpath(daemon!);
 let preview:Awaited<ReturnType<typeof openSyntheticAgentPreview>>|undefined,ordinary:Awaited<ReturnType<typeof openPreview>>|undefined;
 try{
  // Never adopt an existing local directory, even if it has a matching name.
  const existing=path.join(parent,'litshop-agent-session-fixture-'+id());await mkdir(existing);await writeFile(path.join(existing,'witness'),'unchanged');
  await assert.rejects(verifySyntheticLaunch({executable,fixtureRoot:existing}));assert.equal(await readFile(path.join(existing,'witness'),'utf8'),'unchanged');
  preview=await openSyntheticAgentPreview({executable,fixtureRoot,assets,port:0});
  const {port,token,ownerSession}=preview,origin='http://127.0.0.1:'+port,headers={Authorization:'Bearer '+token,'X-Litshop-Synthetic':'1'};
  const get=()=>request(port,'/api/synthetic-agent/status','GET',headers);
  const post=(command:unknown,h:Record<string,string>={})=>request(port,'/api/synthetic-agent/control','POST',{...headers,Origin:origin,'Content-Type':'application/json',...h},JSON.stringify(command));
  const ok=(r:Awaited<ReturnType<typeof request>>)=>{assert.equal(r.status,200,r.body);assert.equal(r.headers['cache-control'],'no-store');assert.equal(r.headers['access-control-allow-origin'],undefined);assert(!r.body.includes(token)&&!r.body.includes(fixtureRoot));return JSON.parse(r.body)};
  const status=async()=>{const v=decodeSyntheticView(ok(await get()));assert(v);return v};
  const until=async(pred:(s:SyntheticAgentView)=>boolean)=>{for(let i=0;i<100;i++){const v=await status();if(pred(v))return v;await pause(30)}throw Error('Synthetic actor status deadline')};
  let serial=0;const control=(v:SyntheticAgentView,operation:SyntheticControl['operation'],text?:string):SyntheticControl=>({session:v.session,viewRevision:v.snapshot.revision,requestId:'test-'+(++serial),operation,...(text!==undefined?{text}:{})});
  const page=await request(port,'/');assert.equal(page.status,200);assert(page.body.includes('合成 ACP 验收')&&page.body.includes('synthetic-agent-preview.js'));assert(!page.body.includes(token));assert.equal(page.headers['referrer-policy'],'no-referrer');
  // Actual static ESM closure of the shared research shell, not a glob.
  const seen=new Set<string>();const visit=async(name:string)=>{if(seen.has(name))return;seen.add(name);const asset=await request(port,'/'+name);assert.equal(asset.status,200,name);assert(asset.headers['content-type']?.includes('javascript'));for(const match of asset.body.matchAll(/(?:from|import)\s*['"]\.\/([A-Za-z0-9_-]+\.js)['"]/g))await visit(match[1])};await visit('synthetic-agent-preview.js');
  for(const reachable of ['composer-popup.js','research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','handoff-presentation.js','handoff-card.js','native-research-contract.js','native-task-port.js'])assert(seen.has(reachable),reachable);
  for(const unreachable of ['browser.js','native-task-transport.js','independent-agent-preview.js','native-agent-settings-owner.js','native-reader-transport.js'])assert.equal((await request(port,'/'+unreachable)).status,404,unreachable);
  assert.equal((await request(port,'/api/synthetic-agent/status')).status,403);
  assert.equal((await request(port,'/api/synthetic-agent/status','GET',{...headers,Authorization:'Bearer '+'0'.repeat(64)})).status,403);
  assert.equal((await request(port,'/api/synthetic-agent/status','GET',{...headers,Host:'evil.example'})).status,403);
  assert.equal((await request(port,'/api/synthetic-agent/status','GET',{...headers,Origin:'https://evil.example'})).status,403);
  assert.equal((await request(port,'/api/synthetic-agent/status','GET',{...headers,'Sec-Fetch-Site':'cross-site'})).status,403);
  for(const route of ['/api/preview/library','/api/preview/capabilities','/api/synthetic-agent/profile','/api/synthetic-agent/file','/api/synthetic-agent/execute','/api/synthetic-agent/network','/../package.json'])assert.equal((await request(port,route,'GET',headers)).status,404);
  const first=await status();assert.equal(first.session.ownerSession,ownerSession);assert.equal(first.phase,'disconnected');assert.equal(first.snapshot.models,undefined);assert.equal(first.snapshot.policy,undefined);
  const start=control(first,'connect');assert.equal((await post(start,{Origin:'http://127.0.0.1:1'})).status,403);assert.equal((await post({...start,argv:['run']})).status,400);
  const dup=JSON.stringify(start).replace('"operation":"connect"','"operation":"connect","operation":"connect"');
  assert.equal((await request(port,'/api/synthetic-agent/control','POST',{...headers,Origin:origin,'Content-Type':'application/json'},dup)).status,400);
  const started=ok(await post(start));assert(decodeSyntheticView(started.view));assert.equal(started.admittedTurn,undefined);assert.equal((await post(start)).status,409);
  const ready=await until(v=>v.phase==='ready'&&v.snapshot.canSend);assert(ready.session.sessionEpoch&&ready.session.conversationId);const epoch=ready.session.sessionEpoch;
  const literal='Literal synthetic input 中文\nline two';
  const send=control(ready,'send',literal);
  assert.equal((await post({...send,session:{...send.session,sessionEpoch:id()}})).status,409);
  assert.equal((await post({...send,text:'测'.repeat(1366)})).status,400);
  const admitted=ok(await post(send));assert.equal(admitted.admittedTurn,'1');assert.deepEqual(admitted.view.snapshot.submissionResult,{requestId:send.requestId,accepted:true});
  const stream=await until(v=>v.snapshot.canStop&&v.snapshot.messages.some(m=>m.kind==='assistant'&&m.text==='[Synthetic ACP fixture] '));assert.equal(stream.session.activeTurn,'1');
  const done=await until(v=>v.phase==='ready'&&v.session.completedTurn==='1');assert.equal(done.session.sessionEpoch,epoch);assert.deepEqual(done.snapshot.messages.map(m=>m.text),[literal,'[Synthetic ACP fixture] '+literal]);assert.equal(done.snapshot.stats?.rounds,1);
  const secondText='cancel exact physical turn',second=control(done,'send',secondText);const admitted2=ok(await post(second));assert.equal(admitted2.admittedTurn,'2');
  // Mailbox admission alone can report Running before the actual worker
  // installs its cancel handle and starts the prompt/observer. Wait for the
  // second peer's real wire chunk, just as the Rust subprocess fixture does.
  const streamingSecond=(v:SyntheticAgentView)=>v.snapshot.canStop&&v.session.activeTurn==='2'&&v.snapshot.messages.some(m=>m.id==='turn:2:assistant'&&m.text==='[Synthetic ACP fixture] ');
  const running=await until(streamingSecond);const staleCancel=control(running,'stop');
  assert.equal((await post({...staleCancel,session:{...staleCancel.session,activeTurn:'1'}})).status,409);
  // Deliberate fresh review of the same physical actor/turn, not a retry of
  // the stale request. If the turn has already ended, fail the fixture rather
  // than claim a successful cancellation or stop a different turn.
  const actual=await status();assert(streamingSecond(actual));assert.equal(actual.session.sessionEpoch,epoch);assert.equal(actual.session.conversationId,running.session.conversationId);assert.notEqual(actual.session.viewId,running.session.viewId);
  const cancelled=ok(await post(control(actual,'stop')));assert.equal(cancelled.admittedTurn,undefined);
  const stopped=await until(v=>v.phase==='ready'&&v.session.completedTurn==='2');assert.equal(stopped.snapshot.stats?.rounds,2);assert(!stopped.archiveFailed);
  assert.deepEqual(stopped.snapshot.messages.map(m=>m.text),[literal,'[Synthetic ACP fixture] '+literal,secondText,'[Synthetic ACP fixture] ']);
  ok(await post(control(stopped,'close')));const ended=await until(v=>v.workerReaped&&v.phase==='closed');assert.equal(ended.snapshot.canSend,false);assert.equal(ended.snapshot.canStop,false);assert.equal(ended.session.sessionEpoch,epoch);
  await preview.close();preview=undefined;
  assert.equal((await readdir(path.join(fixtureRoot,'library','units'))).length,0);
  await assert.rejects(lstat(path.join(fixtureRoot,'config/litshop/network-routes.json')));
  // Reopen this exact generated empty fixture via the ordinary *read-only*
  // server, not the synthetic mode. No session endpoint or active capability.
  await writeFile(path.join(fixtureRoot,'.litshop-preview.json'),JSON.stringify({version:1,purpose:'litshop-dev-preview'}),{flag:'wx'});
  ordinary=await openPreview({root:fixtureRoot,daemon:executable,assets,port:0});
  const caps=ok(await request(ordinary.port,'/api/preview/capabilities','GET',{'X-Litshop-Preview':'1'}));assert.equal(caps.readOnly,true);assert(!('syntheticAgentRuntime' in caps));
  assert.equal((await request(ordinary.port,'/api/synthetic-agent/status','GET',headers)).status,404);
  const projects=ok(await request(ordinary.port,'/api/preview/research','GET',{'X-Litshop-Preview':'1'}));assert.equal(projects.projects.length,1);assert.equal(projects.projects[0].id,ended.session.projectId);
 }finally{await ordinary?.close();await preview?.close();await rm(parent,{recursive:true,force:true})}
});
