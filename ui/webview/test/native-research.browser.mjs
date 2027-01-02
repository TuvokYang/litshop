// Real packaged native WebView entry, isolated test-only postMessage host.
// This does not start a real provider or expose a browser owner endpoint.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const dist=process.env.WEBVIEW_DIST?path.resolve(process.env.WEBVIEW_DIST):fileURLToPath(new URL('../dist/',import.meta.url)),temporary=await mkdtemp(path.join(tmpdir(),'litshop-native-research-view-'));
const evidence=process.env.EVIDENCE_DIR??temporary;await mkdir(evidence,{recursive:true});
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
 const name=new URL(req.url,'http://localhost').pathname.slice(1);
 if(name==='native-research-test.html'){
  const css=['gallery.css','research.css','rich-content.css','api-statistics.css','native-research.css'];
  return res.writeHead(200,{'Content-Type':'text/html'}).end(`<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; connect-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self';">${css.map(f=>`<link rel="stylesheet" href="${f}">`).join('')}</head><body class="native-research-body"><main id="workspace"></main><script type="module" src="native-research-index.js"></script></body></html>`);
 }
 if(!/^(?:[a-z0-9_-]+\/)*[a-z0-9_.-]+$/i.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':mime[path.extname(name)],'Cache-Control':'no-store'}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const base='http://127.0.0.1:'+server.address().port;
let browser,ws,next=0,exited=false;const errors=[],requests=[];
const ready={version:1,type:'nativeResearch.snapshot',revision:1,locale:'zh-CN',kind:'manual',role:'verifier',title:'文献依据验证',summary:'核对原文与实验记录。',state:{phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:true,archiveFailed:false,workerReaped:false},messages:[{human:true,text:'核对引用与证据。',complete:true},{human:false,text:'已核对两项。\n\n- 保留原始文献。\n- 继续验证摘要。',complete:true}],hasMore:false,busy:false};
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
 await call('Page.navigate',{url:base+'/native-research-test.html'});await wait('window.testIntents?.some(x=>x.type==="nativeResearch.ready")');
 await send({...ready,ownerSession:'forged'});assert.equal(await evaluate('document.querySelectorAll(".native-research").length'),0);
 await send(ready);await wait('document.querySelectorAll(".message").length===2');
 const geometry=await evaluate(`(()=>{const p=document.querySelector('.composer-shell').getBoundingClientRect(),h=document.querySelector('.message.human').getBoundingClientRect(),a=document.querySelector('.message.api-result').getBoundingClientRect(),c=document.querySelector('.conversation').getBoundingClientRect();return {composer:p.width,conversation:c.width,humanRight:c.left+document.querySelector('.conversation').clientWidth-h.right,apiLeft:a.left-c.left,human:h.width,api:a.width}})()`);
 assert.equal(geometry.composer,780);assert.ok(geometry.conversation<=780&&Math.abs(geometry.humanRight)<2&&Math.abs(geometry.apiLeft)<2&&geometry.human<=780*.7&&geometry.api<=780*.9,JSON.stringify(geometry));
 assert.equal(await evaluate('document.body.innerText.includes("固定 ACP")'),false);
 assert.equal(await evaluate('document.querySelectorAll(".task-head").length'),1);
 assert.equal(await evaluate('document.querySelectorAll(".composer-shell").length'),1);
 assert.deepEqual(await evaluate(`[...document.querySelectorAll('.composer-input-actions > button, .composer-input-actions > .dropdown > button')].map(b=>b.querySelector('img')?.src.split('/').at(-1))`),['at-sign.svg','add.svg','grid.svg','mic.svg','send.svg']);
 assert.equal(await evaluate('document.querySelectorAll(".context-unknown").length'),1);
 await evaluate('document.querySelector(".ring-button").click()');
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".context-breakdown dd")].map(n=>n.textContent)'),['—','—','—','—']);
 await evaluate('document.querySelector(".ring-button").click()');
 await evaluate('document.querySelector(\'button[aria-label="请求收回任务"]\').click()');assert.deepEqual(await evaluate('window.testIntents.at(-1)'),{version:1,type:'nativeResearch.intent',revision:1,operation:'reclaim'});
 await writeFile(path.join(evidence,'native-research-ready.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));

 // Preserve both selection endpoints/direction on status, with no
 // submit intent from a Ctrl+Enter IME composition event.
 const beforeIme=await evaluate('window.testIntents.length');
 await evaluate(`(()=>{const t=document.querySelector('textarea');t.value='甲乙丙丁';t.focus();t.dispatchEvent(new Event('input',{bubbles:true}));t.setSelectionRange(1,3,'backward');t.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true,bubbles:true}))})()`);
 assert.equal(await evaluate('window.testIntents.length'),beforeIme);
 await send({...ready,revision:2});
 assert.deepEqual(await evaluate(`(()=>{const t=document.querySelector('textarea');return {value:t.value,start:t.selectionStart,end:t.selectionEnd,direction:t.selectionDirection,focused:document.activeElement===t}})()`),{value:'甲乙丙丁',start:1,end:3,direction:'backward',focused:true});
 await evaluate(`(()=>{const t=document.querySelector('textarea');t.value='手动发送';t.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('button[aria-label="发送"]').click()})()`);
 assert.deepEqual(await evaluate('window.testIntents.at(-1)'),{version:1,type:'nativeResearch.intent',revision:2,operation:'send',text:'手动发送'});
 await send({...ready,revision:3,state:{...ready.state,phase:'running',canSend:false,canStop:true,activeText:'正在核对实验。'},clearDraft:'手动发送'});
 assert.equal(await evaluate('document.querySelector("textarea").value'),'');
 await evaluate('document.querySelector(\'button[aria-label="暂停"]\').click()');
 assert.deepEqual(await evaluate('window.testIntents.at(-1)'),{version:1,type:'nativeResearch.intent',revision:3,operation:'stop'});
 await evaluate('document.body.classList.add("vscode-dark")');await wait('document.documentElement.dataset.theme==="dark"');
 await writeFile(path.join(evidence,'native-research-running-dark.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 // The same production pane can mount a separately selected Coordinator,
 // with actual summary and checklist data and a non-displacing disclosure.
 await call('Page.navigate',{url:base+'/native-research-test.html'});await wait('window.testIntents?.some(x=>x.type==="nativeResearch.ready")');
 const coordinator={...ready,canControlGraph:true,canControlResident:true,kind:'coordinator',role:'coordinator',title:'研究协调',summary:'整理文献与安排验证。',state:{...ready.state,canReclaim:false},todos:[{title:'整理证据',status:'done'},{title:'安排复现',status:'running'}]};
 await send(coordinator);await wait('document.querySelector(".task-progress-trigger")!==null');
 await evaluate('[...document.querySelectorAll("button")].find(b=>b.getAttribute("aria-label")==="研究图").click()');
 await evaluate('[...document.querySelectorAll("button")].find(b=>b.getAttribute("aria-label")==="常驻验证器").click()');
 assert.deepEqual(await evaluate('window.testIntents.at(-1)'),{version:1,type:'nativeResearch.intent',revision:coordinator.revision,operation:'resident'});
 assert.equal(await evaluate("document.querySelectorAll('button[aria-label=\"常驻验证器\"]').length"),1);
 await evaluate('[...document.querySelectorAll("button")].find(b=>b.getAttribute("aria-label")==="研究图").click()');
 const graphIntent=await evaluate('window.testIntents.at(-1)');assert.deepEqual(graphIntent,{version:1,type:'nativeResearch.intent',revision:coordinator.revision,operation:'graph'});
 assert.ok(await evaluate('!document.body.innerText.includes("selectionId")&&!document.body.innerText.includes("reviewId")'));

 assert.equal(await evaluate('document.querySelector(".task-progress-trigger").getAttribute("aria-expanded")'),'false');
 const before=await evaluate('document.querySelector(".composer-shell").getBoundingClientRect().top');
 await evaluate('document.querySelector(".task-progress-trigger").click()');await wait('document.querySelectorAll(".progress-overlay .todo-record").length===2');
 assert.equal(await evaluate('document.querySelector(".composer-shell").getBoundingClientRect().top'),before);
 await writeFile(path.join(evidence,'native-research-coordinator.png'),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 await send({...coordinator,revision:2,state:{phase:'failed',canStart:true,canSend:false,canStop:false,canClose:false,canReclaim:false,archiveFailed:false,workerReaped:true,connectionFailure:'handshake'}});await wait('document.body.innerText.includes("ACP 握手失败")');await evaluate('document.querySelector(\'button[data-field="agent"]\').click()');assert.ok(await evaluate("[...document.querySelectorAll('button')].some(b=>b.getAttribute('aria-label')==='连接 Agent')"));
 await evaluate('[...document.querySelectorAll("button")].find(b=>b.getAttribute("aria-label")==="连接 Agent").click()');assert.deepEqual(await evaluate('window.testIntents.at(-1)'),{version:1,type:'nativeResearch.intent',revision:2,operation:'start'});
 assert.deepEqual(errors,[]);assert.ok(requests.every(url=>url.startsWith(base+'/')));
 console.log('Native research production WebView: exact host intents, 780px, left/right alignment, light/dark, no fixture disclosure.');
}finally{ws?.close();browser?.kill();await new Promise(r=>server.close(r));await pause(200);await rm(temporary,{recursive:true,force:true,maxRetries:3})}
