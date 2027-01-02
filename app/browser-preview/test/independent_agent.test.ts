import assert from 'node:assert/strict';
import test from 'node:test';
import http from 'node:http';
import path from 'node:path';
import os from 'node:os';
import {randomUUID} from 'node:crypto';
import {mkdtemp,realpath,rm,lstat,readdir,mkdir,writeFile,readFile} from 'node:fs/promises';
import {openIndependentAgentPreview,loadIndependentPreviewAssets} from '../src/independent_agent_server';
import {verifyIndependentFixtureLaunch} from '../../vscode/src/independent_agent_client';
import {decodeIndependentFixtureControl,decodeIndependentFixtureView,type IndependentFixtureView,type IndependentFixtureControl} from '../../../ui/webview/src/independent-agent-contract';
const daemon=process.env.LITSHOP_PREVIEW_TEST_DAEMON,assets=path.resolve(__dirname,'../../../ui/webview/dist');
const pause=(ms:number)=>new Promise(r=>setTimeout(r,ms));
test('ordinary fixture wire rejects unscoped fields and noncanonical input',()=>{
 const v={viewId:randomUUID(),operation:'send',text:'中文'};
 assert(decodeIndependentFixtureControl(v));
 for(const bad of [{...v,profileId:randomUUID()},{...v,argv:['run']},{...v,text:'测'.repeat(1366)},{...v,operation:'stop'},{...v,text:'\u0001'},{...v,viewId:'not-an-id'}])assert.equal(decodeIndependentFixtureControl(bad),undefined);
});
test('Independent preview loads the exact complete ESM asset closure without unrelated files',async()=>{
 const loaded=await loadIndependentPreviewAssets(assets),seen=new Set<string>(),pending=['independent-agent-preview.js'];
 while(pending.length){const name=pending.pop()!;if(seen.has(name))continue;seen.add(name);
  const asset=loaded.get('/'+name);assert(asset,'Missing module '+name);assert.equal(asset.type,'text/javascript; charset=utf-8');
  for(const match of asset.bytes.toString('utf8').matchAll(/(?:from|import)\s*['"]\.\/([A-Za-z0-9_-]+\.js)['"]/g))pending.push(match[1]);
 }
 assert(seen.has('composer-popup.js')&&seen.has('research-evidence-dialog.js'));assert(!loaded.has('/package.json')&&!loaded.has('/browser.js'));
});
function request(port:number,route:string,method='GET',headers:Record<string,string>={},data?:string){
 return new Promise<{status:number;headers:http.IncomingHttpHeaders;body:string}>((resolve,reject)=>{const req=http.request({hostname:'127.0.0.1',port,path:route,method,headers},res=>{const chunks:Buffer[]=[];res.on('data',b=>chunks.push(b));res.on('end',()=>resolve({status:res.statusCode!,headers:res.headers,body:Buffer.concat(chunks).toString('utf8')}))});req.on('error',reject);req.end(data)})
}
test('real ordinary ACP via private HTTP: send, stop, close, reopen normalized history',{skip:!daemon,timeout:60000},async()=>{
 const parent=await realpath(await mkdtemp(path.join(os.tmpdir(),'litshop-independent-http-'))),fixtureRoot=path.join(parent,'litshop-independent-agent-fixture-'+randomUUID()),executable=await realpath(daemon!);
 let preview:Awaited<ReturnType<typeof openIndependentAgentPreview>>|undefined;
 try{
  const existing=path.join(parent,'litshop-independent-agent-fixture-'+randomUUID());await mkdir(existing);await writeFile(path.join(existing,'witness'),'unchanged');await assert.rejects(verifyIndependentFixtureLaunch({fixtureRoot:existing,executable}));assert.equal(await readFile(path.join(existing,'witness'),'utf8'),'unchanged');
  preview=await openIndependentAgentPreview({executable,fixtureRoot,assets,port:0});
  const {port,token}=preview,origin='http://127.0.0.1:'+port,headers={Authorization:'Bearer '+token,'X-Litshop-Independent-Fixture':'1'};
  const get=()=>request(port,'/api/independent-agent/status','GET',headers);
  const post=(command:unknown,h:Record<string,string>={})=>request(port,'/api/independent-agent/control','POST',{...headers,Origin:origin,'Content-Type':'application/json',...h},JSON.stringify(command));
  const ok=(r:Awaited<ReturnType<typeof request>>)=>{assert.equal(r.status,200,r.body);assert.equal(r.headers['cache-control'],'no-store');assert(!r.body.includes(token)&&!r.body.includes(fixtureRoot));return JSON.parse(r.body)};
  const status=async()=>{const v=decodeIndependentFixtureView(ok(await get()));assert(v);return v};
  const until=async(pred:(s:IndependentFixtureView)=>boolean)=>{for(let i=0;i<200;i++){const v=await status();if(pred(v))return v;assert.notEqual(v.phase,'failed');await pause(25)}throw Error('Fixture actor deadline')};
  const control=(v:IndependentFixtureView,operation:IndependentFixtureControl['operation'],text?:string):IndependentFixtureControl=>({viewId:v.viewId,operation,...(text!==undefined?{text}:{})});
  const page=await request(port,'/');assert.equal(page.status,200);assert(page.body.includes('非真实模型')&&page.body.includes('independent-agent-preview.js'));assert(!page.body.includes(token));
  // Resolve the real browser ESM closure through the actual HTTP asset ACL,
  // including imports of the shared conversation/Markdown components.
  const seen=new Set<string>();const visit=async(name:string)=>{if(seen.has(name))return;seen.add(name);const asset=await request(port,'/'+name);assert.equal(asset.status,200,name);assert(asset.headers['content-type']?.includes('javascript'));for(const match of asset.body.matchAll(/(?:from|import)\s*['"]\.\/([A-Za-z0-9_-]+\.js)['"]/g))await visit(match[1])};await visit('independent-agent-preview.js');assert(seen.has('independent-chat-view.js')&&seen.has('rich-content.js'));
  for(const reachable of ['research-evidence-dialog.js','research-evidence-presentation.js','research-graph-records.js','native-research-contract.js','native-task-port.js','agent-settings-contract.js'])assert(seen.has(reachable),reachable);
  // The shared pure contracts are reachable, but unrelated physical/native
  // browser transports remain outside this controlled fixture's static ACL.
  for(const unreachable of ['browser.js','native-task-transport.js','native-agent-settings-owner.js','native-reader-transport.js'])assert.equal((await request(port,'/'+unreachable)).status,404,unreachable);
  assert.equal((await request(port,'/api/independent-agent/status')).status,403);
  assert.equal((await request(port,'/api/independent-agent/status','GET',{...headers,Host:'evil.example'})).status,403);
  assert.equal((await request(port,'/api/independent-agent/status','GET',{...headers,'Sec-Fetch-Site':'cross-site'})).status,403);
  for(const route of ['/api/preview/capabilities','/api/independent-agent/profile','/api/synthetic-agent/status','/api/independent-agent/execute','/../package.json'])assert.equal((await request(port,route,'GET',headers)).status,404);
  const initial=await status();assert.equal(initial.phase,'disconnected');assert.equal(initial.history[0].summary.messageCount,0);
  const start=control(initial,'start');assert.equal((await post({...start,argv:['run']})).status,400);assert.equal((await post(start,{Origin:'http://127.0.0.1:1'})).status,403);
  ok(await post(start));assert.equal((await post(start)).status,409);
  const ready=await until(v=>v.phase==='ready'&&v.canSend),epoch=ready.epoch;
  const text='Actual standalone HTTP 中文\nline two';
  assert.equal(ok(await post(control(ready,'send',text))).admittedTurn,'1');
  const stream=await until(v=>v.phase==='running'&&v.canStop);assert.equal(stream.activeText,'[Synthetic ACP fixture] ');
  const done=await until(v=>v.phase==='ready'&&v.outcome==='completed');assert.equal(done.epoch,epoch);
  assert.deepEqual(done.history.flatMap(p=>p.chunks).map(c=>c.text),[text,'[Synthetic ACP fixture] '+text]);
  const cancelText='actual peer cancel';assert.equal(ok(await post(control(done,'send',cancelText))).admittedTurn,'2');
  const running=await until(v=>v.canStop);ok(await post(control(running,'stop')));
  const stopped=await until(v=>v.phase==='ready'&&v.outcome==='cancelled');assert.equal(stopped.history.flatMap(p=>p.chunks).filter(c=>c.human).length,2);
  ok(await post(control(stopped,'close')));const ended=await until(v=>v.phase==='closed'&&v.workerReaped);assert(ended.canStart);
  ok(await post(control(ended,'start')));const reopened=await until(v=>v.phase==='ready'&&v.canSend);
  assert.notEqual(reopened.epoch,epoch);assert.deepEqual(reopened.history,ended.history);
  await preview.close();preview=undefined;
  assert((await lstat(path.join(fixtureRoot,'config/litshop/research-chats.sqlite3'))).isFile());assert.equal((await readdir(path.join(fixtureRoot,'chats'))).length,1);
  await assert.rejects(lstat(path.join(fixtureRoot,'studies')));await assert.rejects(lstat(path.join(fixtureRoot,'config/litshop/network-routes.json')));
 }finally{await preview?.close();await rm(parent,{recursive:true,force:true})}
});
