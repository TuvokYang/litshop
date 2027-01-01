// Real packaged research WebView, isolated typed handoff journal host.
// This does not start a real provider or expose a browser owner endpoint.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const dist=fileURLToPath(new URL('../dist/',import.meta.url)),temporary=await mkdtemp(path.join(tmpdir(),'litshop-handoff-view-'));
const evidence=process.env.EVIDENCE_DIR??temporary;await mkdir(evidence,{recursive:true});
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
 const name=new URL(req.url,'http://localhost').pathname.slice(1);
 if(!/^(?:[a-z0-9_-]+\/)*[a-z0-9_.-]+$/i.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':mime[path.extname(name)],'Cache-Control':'no-store'}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const base='http://127.0.0.1:'+server.address().port;
let browser,ws,next=0,exited=false;const errors=[],requests=[];
const source={kind:'task',id:'11111111-1111-4111-8111-111111111111',title:'证据整理',role:'researcher',location:'exact'};
const target={kind:'task',id:'22222222-2222-4222-8222-222222222222',title:'实验验证',role:'verifier',location:'exact'};
const scope={projectId:'33333333-3333-4333-8333-333333333333',generation:'3',viewRevision:34};
const row={eventId:'44444444-4444-4444-8444-444444444444',sequence:'10',revision:'11',generation:'3',source,target,direction:'outgoing',kind:'verification',state:'api_admitted',route:{outputPort:'verification_failed',inputSlot:'correction_input',graphRevision:'3',schemaKind:5,schemaVersion:1,sourceTurn:'8',protocol:'xml'},summary:'已核对文献依据，交由验证器复现实验。',createdMs:1700000000000,updatedMs:1700000001000,attempts:1,referenceCount:1,artifactCount:1,todoCount:1};
const query=e=>({...scope,participant:{kind:e.kind,id:e.id}});
const attempt='55555555-5555-4555-8555-555555555555';
const snapshot=e=>({version:1,type:'research.snapshot',snapshot:{projectId:scope.projectId,taskId:e.id,revision:scope.viewRevision,taskTitle:e.title,role:e.role,status:e===source?'completed':'running',progress:{selection:'task',projectTitle:'实验研究',projectGeneration:'3',taskCounts:{done:1,total:2},todoCounts:{done:0,total:0},transcriptAvailable:false,...(e===source?{lastAttemptId:attempt,attempts:[{id:attempt,status:'completed',times:{}}]}:{})},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]}});
const history=(e,direction)=>({version:1,type:'research.handoff-history.snapshot',history:{...query(e),rows:[{...row,direction}],hasMore:false}});
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--disk-cache-size=1024','--remote-debugging-port=0','--user-data-dir='+temporary,'about:blank'],{stdio:['ignore','ignore','ignore']});browser.on('exit',()=>{exited=true});
 let debug;for(let i=0;i<150&&!exited;i++){try{debug=Number((await readFile(path.join(temporary,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(debug)break}catch{}await pause(50)}
 assert.ok(debug,'isolated Chromium unavailable');const pages=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);await new Promise((ok,no)=>{ws.addEventListener('open',ok,{once:true});ws.addEventListener('error',no,{once:true})});
 const pending=new Map();ws.addEventListener('message',e=>{const m=JSON.parse(e.data);if(m.id){const c=pending.get(m.id);pending.delete(m.id);m.error?c?.reject(Error(m.error.message)):c?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);else if(m.method==='Network.requestWillBeSent')requests.push(m.params.request.url)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 const wait=async expr=>{for(let i=0;i<100;i++){if(await evaluate(expr))return;await pause(40)}throw Error('wait '+expr)};
 const send=async s=>{await evaluate('window.postMessage('+JSON.stringify(s)+',"*")');await pause(80)};
 await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'window.testIntents=[];window.acquireVsCodeApi=()=>({postMessage:m=>window.testIntents.push(m)});'});
 await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/index.html'});await wait('window.testIntents?.some(x=>x.type==="research.ready")');
 await send(snapshot(source));await send(history(source,'outgoing'));
 await send({version:1,type:'research.task-history.snapshot',history:{projectId:scope.projectId,generation:scope.generation,viewRevision:scope.viewRevision,taskId:source.id,attemptId:attempt,claimRevision:'4',availability:'available',totalTurns:2,hasMore:false,turns:[{index:0,startedMs:row.createdMs-2000,endedMs:row.createdMs-1000,outcome:'completed',profileName:'研究器',userText:'先核对证据',assistantText:'证据已整理。'},{index:1,startedMs:row.createdMs+2000,endedMs:row.createdMs+3000,outcome:'completed',profileName:'研究器',userText:'检查交接状态',assistantText:'已记录交接。'}]}});
 await wait('document.querySelectorAll(".message").length===5');
 const order=await evaluate('[...document.querySelectorAll(".conversation .message")].map(n=>n.classList.contains("handoff-card")?"handoff":n.dataset.historyTurn??"reply")');assert.deepEqual(order,['0','reply','handoff','1','reply']);
 await wait('document.querySelectorAll(".handoff-card.outgoing").length===1');
 const geo=await evaluate(`(()=>{const a=document.querySelector('.handoff-card').getBoundingClientRect(),c=document.querySelector('.composer-shell').getBoundingClientRect();return {card:a.width,composer:c.width,left:a.left-c.left,icons:[...document.querySelectorAll('.handoff-endpoint img')].map(i=>i.complete&&i.naturalWidth>0)}})()`);
 assert.equal(geo.composer,780);assert.ok(geo.card<=546&&geo.left>=0&&geo.icons.length===2&&geo.icons.every(Boolean),JSON.stringify(geo));
 assert.equal(await evaluate('document.body.innerText.includes("44444444")'),false);assert.ok(await evaluate('document.querySelector(".handoff-route-ports").innerText==="verification_failed → correction_input"'));
 assert.ok(await evaluate('document.querySelector(".handoff-card").innerText.includes("传出")&&document.querySelector(".handoff-card").innerText.includes("已受理")'));
 await evaluate('document.querySelector(".handoff-card").scrollIntoView({block:"center"})');await pause(80);
 assert.ok(await evaluate('(()=>{const c=document.querySelector(".handoff-card");return c.scrollHeight<=c.clientHeight+1&&c.querySelector(".handoff-summary").getBoundingClientRect().height>0})()'));
 await writeFile(path.join(evidence,'handoff-outgoing.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 await evaluate('document.querySelector(".handoff-summary").click()');
 const request=await evaluate('window.testIntents.at(-1)');assert.equal(request.type,'research.handoff-detail.request');assert.equal(request.query.eventId,row.eventId);
 await send({version:1,type:'research.handoff-detail.response',requestId:request.requestId,detail:{...request.query,references:[{status:'attached',doi:'10.1000/example',page:3}],artifacts:['results/table.csv'],todoCount:1,verification:{category:'experiment_reproduction',outcome:'supported',summary:'实验结果支持原报告。',referenceCount:1,artifactCount:1}}});
 await wait('document.querySelector(".handoff-detail")?.innerText.includes("results/table.csv")');
 await evaluate('document.querySelector(".handoff-card").scrollIntoView({block:"center"})');await pause(80);
 assert.ok(await evaluate('(()=>{const c=document.querySelector(".handoff-card");return c.scrollHeight<=c.clientHeight+1&&c.querySelector(".handoff-detail").getBoundingClientRect().bottom<=c.getBoundingClientRect().bottom})()'));
 await writeFile(path.join(evidence,'handoff-outgoing-expanded.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 await evaluate('document.querySelector("button.handoff-endpoint").click()');
 const nav=await evaluate('window.testIntents.at(-1)');assert.equal(nav.type,'research.handoff.navigate');assert.equal(nav.query.eventId,row.eventId);assert.equal(nav.query.target.id,target.id);
 await send(snapshot(target));await send(history(target,'incoming'));await wait('document.querySelectorAll(".handoff-card.incoming").length===1');
 assert.ok(await evaluate('document.querySelector(".handoff-card").innerText.includes("传入")&&document.querySelector("button.handoff-endpoint").innerText==="证据整理"'));
 // Delayed previous-participant data may not displace the active target.
 await send(history(source,'outgoing'));assert.equal(await evaluate('document.querySelectorAll(".handoff-card.incoming").length'),1);
 await writeFile(path.join(evidence,'handoff-incoming.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 // Old attempt/epoch cannot jump to the latest task. Preserve the same
 // incoming card but explicitly label original history; no current role icon.
 const historical=history(target,'incoming');historical.history.rows[0].source={kind:'task',id:source.id,title:source.title,location:'historical'};
 await send(historical);await wait('document.querySelector(".handoff-historical")!==null');assert.equal(await evaluate('document.querySelectorAll("button.handoff-endpoint").length'),0);
 assert.equal(await evaluate('document.querySelectorAll(".handoff-endpoint img").length'),1);
 await writeFile(path.join(evidence,'handoff-historical.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 assert.deepEqual(errors,[]);assert.ok(requests.every(url=>url.startsWith(base+'/')));
 console.log('Actual shared WebView: same journal event outgoing/incoming, real role icons, exact detail/navigation intents, stale rejection, 780px geometry.');
}finally{ws?.close();browser?.kill();await new Promise(r=>server.close(r));await pause(200);await rm(temporary,{recursive:true,force:true,maxRetries:3})}
