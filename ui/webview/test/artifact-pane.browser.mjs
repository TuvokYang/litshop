// Actual shared ResearchView + exact verified owner-document projection,
// isolated synthetic data only. This is not an ordinary browser backend grant.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createHash} from 'node:crypto';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const dist=fileURLToPath(new URL('../dist/',import.meta.url));
const temp=await mkdtemp(path.join(tmpdir(),'litshop-artifact-pane-'));
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml','.woff2':'font/woff2'};
const server=createServer(async(req,res)=>{
 const name=new URL(req.url,'http://localhost').pathname.slice(1);
 if(!/^(?:[a-z0-9_-]+\/)*[a-z0-9_.-]+$/i.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':mime[path.extname(name)],'Cache-Control':'no-store'}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const base='http://127.0.0.1:'+server.address().port;
let chrome,ws,next=0,exited=false;const errors=[],requests=[];
try{
 chrome=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--remote-debugging-port=0','--user-data-dir='+temp,'about:blank'],{stdio:['ignore','ignore','ignore']});chrome.on('exit',()=>{exited=true});
 let port;for(let i=0;i<150&&!exited;i++){try{port=Number((await readFile(path.join(temp,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(port)break}catch{}await pause(50)}
 assert.ok(port,'Chromium fixture unavailable');const pages=await(await fetch('http://127.0.0.1:'+port+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);await new Promise((ok,no)=>{ws.addEventListener('open',ok,{once:true});ws.addEventListener('error',no,{once:true})});
 const pending=new Map();ws.addEventListener('message',e=>{const m=JSON.parse(e.data);if(m.id){const c=pending.get(m.id);pending.delete(m.id);m.error?c?.reject(Error(m.error.message)):c?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);else if(m.method==='Network.requestWillBeSent')requests.push(m.params.request.url)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'window.fixtureIntents=[];window.acquireVsCodeApi=()=>({postMessage:m=>window.fixtureIntents.push(m)});'});
 await call('Emulation.setDeviceMetricsOverride',{width:1200,height:800,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/index.html'});for(let i=0;i<100;i++){if(await evaluate('document.readyState==="complete"'))break;await pause(30)}
 const projectId='00000000-0000-4000-8000-000000000001',taskId='00000000-0000-4000-8000-000000000002',sourceText='print("verified synthetic")\n';
 const artifact={projectId,receiptId:'1d0bd3e9-657b-4ae9-aa17-1e5a161042d3',file:{workspaceId:'00000000-0000-4000-8000-000000000003',generation:2,relativePath:'results/fixture.py',sha256:createHash('sha256').update(sourceText).digest('hex')},kind:'source',documentHandle:'scoped-opaque-handle-1',actions:['open']};
 const snapshot={projectId,taskId,revision:3,taskTitle:'合成预览',status:'completed',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],artifacts:[artifact],artifactCapabilities:{source:['open']}};
 const exact={projectId,taskId,viewRevision:3,artifact,sourceText};
 assert.equal(await evaluate(`(async()=>{const {ResearchView}=await import('./research-view.js');const host=document.createElement('div');
  host.id='fixture-root';Object.assign(host.style,{position:'fixed',inset:'0',display:'flex',minWidth:'0',minHeight:'0'});document.body.replaceChildren(host);
  const view=new ResearchView(host,{send:m=>window.fixtureIntents.push(m)});window.fixtureView=view;
  if(!view.applyHostMessage({version:1,type:'research.snapshot',snapshot:${JSON.stringify(snapshot)}}))return false;
  return await view.applyArtifactDocument(${JSON.stringify(exact)});})()`),true);
 const geometry=()=>evaluate(`(()=>{const p=document.querySelector('.artifact-tab-panel'),c=document.querySelector('.research-view'),b=document.querySelector('.composer-shell'),h=document.querySelector('.artifact-panel-resize');return {right:p.getBoundingClientRect().width,center:c.getBoundingClientRect().width,composer:b.getBoundingClientRect().width,source:p.querySelector('.artifact-tab-source')?.textContent,handle:h?{x:h.getBoundingClientRect().left+3,y:h.getBoundingClientRect().top+80}:null}})()`);
 const first=await geometry();assert.equal(first.source,sourceText);assert(first.right>300&&first.center>=340&&first.composer<=780&&first.handle);
 const before=await evaluate('window.fixtureIntents.length');
 await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',buttons:1,clickCount:1,x:first.handle.x,y:first.handle.y});
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',button:'left',buttons:1,x:first.handle.x-75,y:first.handle.y});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',buttons:0,x:first.handle.x-75,y:first.handle.y});
 const resized=await geometry();assert(Math.abs(resized.right-first.right-75)<3,JSON.stringify({first,resized}));assert(resized.center>=340&&resized.composer<=780&&resized.source===sourceText);
 await evaluate('document.querySelector(".artifact-panel-fold").click()');const folded=await geometry();assert.equal(folded.right,28);assert.equal(folded.source,undefined);assert(folded.composer<=780);
 await evaluate('document.querySelector(".artifact-panel-fold").click()');const reopened=await geometry();assert(Math.abs(reopened.right-resized.right)<2);assert.equal(reopened.source,sourceText);
 await evaluate('document.querySelector(".artifact-panel-resize").focus()');
 await call('Input.dispatchKeyEvent',{type:'keyDown',key:'ArrowLeft'});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'ArrowLeft'});
 const keyboard=await geometry();assert(Math.abs(keyboard.right-reopened.right-16)<3);
 await call('Emulation.setDeviceMetricsOverride',{width:500,height:680,deviceScaleFactor:1,mobile:false});await pause(100);
 const narrow=await geometry();assert(narrow.center>=249&&narrow.composer<=narrow.center&&narrow.right<=251,JSON.stringify(narrow));
 assert.equal(await evaluate('window.fixtureIntents.length'),before);assert.deepEqual(errors,[]);
 assert(requests.every(u=>u.startsWith(base+'/')||u==='about:blank'||u.startsWith('data:')));
 console.log('Actual shared ResearchView verified document: pointer + keyboard resize, fold/reopen, narrow center, no host mutation.');
}finally{try{ws?.close()}catch{};chrome?.kill();await pause(250);await new Promise(r=>server.close(r));await rm(temp,{recursive:true,force:true})}
