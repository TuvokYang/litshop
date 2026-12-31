// Production settings entry point with isolated test-only native bridge.
// Never attach to an actual owner registry or expose settings via HTTP.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const dist=fileURLToPath(new URL('../dist/',import.meta.url));
const temporary=await mkdtemp(path.join(tmpdir(),'litshop-settings-'));
const evidence=process.env.EVIDENCE_DIR??temporary;await mkdir(evidence,{recursive:true});
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
 const name=new URL(req.url,'http://localhost').pathname.slice(1);
 if(name==='settings-test.html'){
  res.writeHead(200,{'Content-Type':'text/html'}).end(`<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; connect-src 'none'; script-src 'self'; style-src 'self'; img-src 'self';"><link rel="stylesheet" href="agent-settings.css"></head><body class="agent-settings-native-body"><main id="agent-settings"></main><script type="module" src="agent-settings-index.js"></script></body></html>`);return;
 }
 if(!/^(?:[a-z0-9_-]+\/)*[a-z0-9_.-]+$/i.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':mime[path.extname(name)],'Cache-Control':'no-store'}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const base='http://127.0.0.1:'+server.address().port;
let browser,ws,next=0;const errors=[],requests=[];let chromeExited=false;
const caps={editRoles:true,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:true,editProfile:true,deleteProfile:true};
const profiles=Array.from({length:24},(_,i)=>({id:'p-'+i,revision:1,name:i?'测试配置 '+i:'ACP 科研配置',enabled:true,roles:['coordinator','executor','verifier','reviewer','writer'],provider:'codex',model:'gpt-5',thinking:'high',capabilities:['ACP','Native'],transport:'both',contextBudget:128000,toolCount:6,connection:{kind:'managed',timeoutSeconds:90,workingDirectory:'temporary',environmentRefCount:2,persistentAuth:true,requireOsIsolation:true,osIsolationAvailable:false},prompt:{template:'evidence',customConfigured:true},network:{mode:'direct',source:'profile'},policies:{edit:'reviewer'}}));
const snapshot={version:1,viewId:'owner-view-1',revision:1,locale:'zh-CN',profiles,resources:[{id:'skill',revision:1,name:'Research evidence',module:'skills',level:'global',selected:true,effective:true,editable:false}],capabilities:caps};
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--disk-cache-size=1024','--remote-debugging-port=0','--user-data-dir='+temporary,'about:blank'],{stdio:['ignore','ignore','ignore']});browser.on('exit',()=>{chromeExited=true});
 let debug;for(let i=0;i<150&&!chromeExited;i++){try{debug=Number((await readFile(path.join(temporary,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(debug)break}catch{}await pause(50)}
 assert.ok(debug,'isolated Chromium unavailable');const pages=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);await new Promise((ok,no)=>{ws.addEventListener('open',ok,{once:true});ws.addEventListener('error',no,{once:true})});
 const pending=new Map();ws.addEventListener('message',e=>{const m=JSON.parse(e.data);if(m.id){const c=pending.get(m.id);pending.delete(m.id);m.error?c?.reject(Error(m.error.message)):c?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);else if(m.method==='Network.requestWillBeSent')requests.push(m.params.request.url)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 const wait=async expr=>{for(let i=0;i<100;i++){if(await evaluate(expr))return;await pause(40)}throw Error('wait '+expr)};
 const capture=async name=>writeFile(path.join(evidence,name),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 const push=async s=>{await evaluate('window.postMessage('+JSON.stringify({version:1,type:'agent.settings.snapshot',snapshot:s})+',"*")');await wait('document.querySelectorAll(".agent-profile-row").length===24')};
 await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'window.testIntents=[];window.acquireVsCodeApi=()=>({postMessage:m=>window.testIntents.push(m)});'});
 await call('Emulation.setDeviceMetricsOverride',{width:730,height:620,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/settings-test.html'});await wait('window.testIntents?.some(m=>m.type==="agent.settings.ready")');
 await push(snapshot);
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].map(b=>b.textContent)'),['模型配置','MCP','Skills','Workflows','Rules']);
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row[open]").length'),0);
 const dimensions=await evaluate('(()=>{const list=document.querySelector(".agent-settings-list"),footer=document.querySelector(".agent-settings-footer"),before=footer.getBoundingClientRect().top;list.scrollTop=400;return {overflow:list.scrollHeight>list.clientHeight,before,after:footer.getBoundingClientRect().top,footer:footer.getBoundingClientRect().bottom}})()');
 assert.ok(dimensions.overflow&&dimensions.before===dimensions.after&&dimensions.footer<=620,JSON.stringify(dimensions));
 await evaluate('document.querySelector(".agent-settings-list").scrollTop=0');await capture('profiles.png');
 await evaluate('(()=>{const s=document.querySelector("input[type=search]");s.focus();s.value="ACP 科研";s.dispatchEvent(new Event("input",{bubbles:true}))})()');
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row:not([hidden])").length'),1);
 assert.equal(await evaluate('document.activeElement===document.querySelector("input[type=search]")'),true);
 await evaluate('document.querySelector(".agent-profile-row summary").click()');
 await wait('!!document.querySelector(".agent-profile-row[open]")');
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".agent-profile-row[open] [role=tab]")].map(b=>b.textContent)'),['连接','能力','工具','提示','高级','网络','日志']);
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=prompt]").click()');
 assert.ok(await evaluate('document.querySelector(".agent-profile-row[open] [role=tabpanel]").textContent.includes("证据")'));
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=network]").click()');
 assert.ok(await evaluate('document.querySelector(".agent-profile-row[open] [role=tabpanel]").textContent.includes("直连")'));
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=connection]").click()');await capture('expanded.png');
 await evaluate('document.querySelector(".agent-profile-row[open] [aria-label=写作]").click()');
 await wait('window.testIntents.some(m=>m.type==="agent.settings.review")');
 const intent=await evaluate('window.testIntents.find(m=>m.type==="agent.settings.review")');
 assert.equal(intent.viewId,'owner-view-1');assert.deepEqual(intent.command,{kind:'set_role',profileId:'p-0',profileRevision:1,role:'writer',enabled:false});
 assert.equal(await evaluate('document.querySelector(".agent-profile-row[open] [aria-label=写作]").checked'),true); // pending not optimistic
 const fresh=structuredClone(snapshot);fresh.viewId='owner-view-2';fresh.revision=2;fresh.profiles[0].revision=2;fresh.profiles[0].roles=fresh.profiles[0].roles.filter(r=>r!=='writer');
 await push(fresh);await wait('document.querySelector(".agent-profile-row[open] [aria-label=写作]")?.checked===false');
 assert.equal(await evaluate('document.querySelector("input[type=search]").value'),'ACP 科研');
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="MCP").click()');
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent'),'不可用');
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="Skills").click()');
 assert.equal(await evaluate('document.querySelector(".agent-settings-list input").disabled'),true);
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="Rules").click()');
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent'),'不可用');
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="模型配置").click()');
 await call('Emulation.setDeviceMetricsOverride',{width:390,height:500,deviceScaleFactor:1,mobile:false});await pause(150);
 assert.ok(await evaluate('document.body.scrollWidth<=390 && document.querySelector(".agent-settings-list").scrollWidth<=document.querySelector(".agent-settings-list").clientWidth+1'));
 await capture('narrow.png');
 await evaluate('document.querySelector(".agent-settings-add").click()');await wait('window.testIntents.some(m=>m.command?.kind==="add_profile")');
 // Same entry point without native bridge: no owner data or command can appear.
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'delete window.acquireVsCodeApi;'});
 await call('Page.navigate',{url:base+'/settings-test.html'});await wait('!!document.querySelector(".agent-settings-nav")');
 await evaluate('window.postMessage('+JSON.stringify({version:1,type:'agent.settings.snapshot',snapshot})+',"*")');
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row").length'),0);
 assert.equal(await evaluate('!!document.querySelector(".agent-settings-add")'),false);
 assert.equal(errors.length,0,JSON.stringify(errors));
 assert.ok(requests.every(url=>url.startsWith(base)||url==='about:blank'),JSON.stringify(requests));
 console.log('Agent settings Chromium acceptance passed: layout/search/scroll/roles/typed owner intent/resources/narrow/empty unauthenticated');
}finally{ws?.close();if(browser&&!chromeExited){browser.kill();await Promise.race([new Promise(r=>browser.once('exit',r)),pause(1000)])}server.close();await rm(temporary,{recursive:true,force:true})}
