// Isolated Chromium acceptance of the production index entry with a synthetic
// native bridge. No provider, account, actual library, or published service.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const dist=fileURLToPath(new URL('../dist/',import.meta.url));
const temporary=await mkdtemp(path.join(tmpdir(),'litshop-composer-chrome-'));
const evidence=process.env.EVIDENCE_DIR??temporary;await mkdir(evidence,{recursive:true});
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
 const name=new URL(req.url,'http://localhost').pathname.slice(1);
 if(!/^(?:[a-z0-9_-]+\/)*[a-z0-9_.-]+$/i.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':mime[path.extname(name)],'Cache-Control':'no-store'}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const base='http://127.0.0.1:'+server.address().port;
let browser,ws,next=0;const errors=[],requests=[];let chromeError="",chromeExited=false;
const snapshot={projectId:'00000000-0000-4000-8000-000000000001',taskId:'00000000-0000-4000-8000-000000000002',revision:1,taskTitle:'自动化合成验收',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'合成研究',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--disk-cache-size=1024','--remote-debugging-port=0','--user-data-dir='+temporary,'about:blank'],{stdio:['ignore','ignore','pipe']});
 browser.stderr.on('data',b=>{if(chromeError.length<2048)chromeError+=b.toString().slice(0,2048-chromeError.length)});browser.on('exit',()=>{chromeExited=true});
 let debug;for(let i=0;i<150&&!chromeExited;i++){try{debug=Number((await readFile(path.join(temporary,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(debug)break}catch{}await pause(50)}
 assert.ok(debug,'isolated Chromium unavailable: '+chromeError);const pages=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);await new Promise((ok,no)=>{ws.addEventListener('open',ok,{once:true});ws.addEventListener('error',no,{once:true})});
 const pending=new Map();ws.addEventListener('message',e=>{const m=JSON.parse(e.data);if(m.id){const c=pending.get(m.id);pending.delete(m.id);m.error?c?.reject(Error(m.error.message)):c?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);else if(m.method==='Network.requestWillBeSent')requests.push(m.params.request.url)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 const wait=async expr=>{for(let i=0;i<100;i++){if(await evaluate(expr))return;await pause(40)}throw Error('wait '+expr)};
 const capture=async name=>writeFile(path.join(evidence,name),Buffer.from((await call('Page.captureScreenshot',{format:'png'})).data,'base64'));
 const push=async s=>{await evaluate('window.postMessage('+JSON.stringify({version:1,type:'research.snapshot',snapshot:s})+',"*")');await wait('!!document.querySelector(".composer-shell")')};
 await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'window.testIntents=[];window.acquireVsCodeApi=()=>({postMessage:m=>window.testIntents.push(m)});'});
 await call('Emulation.setDeviceMetricsOverride',{width:1200,height:820,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/index.html'});await wait('window.testIntents?.some(m=>m.type==="research.ready")');
 await push(snapshot);await pause(120);
 const geometry=()=>evaluate(`(()=>{const shell=document.querySelector('.composer-shell'),i=shell.querySelector('textarea'),bar=shell.querySelector('.composer-toolbar'),a=shell.querySelector('.composer-authority'),comp=shell.querySelector('.composer');const box=e=>e.getBoundingClientRect();const css=getComputedStyle(i);return {shell:box(shell).width,input:box(i).height,line:parseFloat(css.lineHeight),padding:parseFloat(css.paddingTop)+parseFloat(css.paddingBottom),authority:box(a).bottom,composer:box(comp).top,bar:box(bar).top,composerBottom:box(comp).bottom,scroll:document.documentElement.scrollWidth,viewport:document.documentElement.clientWidth,controls:[...bar.querySelectorAll('button')].map(b=>({h:box(b).height,w:box(b).width,wide:b.querySelector('.wide-value')?getComputedStyle(b.querySelector('.wide-value')).display:undefined,narrow:b.querySelector('.narrow-value')?getComputedStyle(b.querySelector('.narrow-value')).display:undefined}))}})()`);
 const readonly=await evaluate(`(()=>{const x=document.querySelector('.composer-shell');return {allDisabled:[...x.querySelectorAll('button')].every(b=>b.disabled),controls:x.querySelectorAll('button').length,input:x.querySelector('textarea').readOnly,stats:x.querySelector('.toolbar-stats').textContent,quota:[...x.querySelectorAll('.quota-control .wide-value')].map(n=>n.textContent),icons:[...x.querySelectorAll('.composer-input-actions img')].map(n=>n.getAttribute('src').split('/').at(-1)),unknown:!!x.querySelector('.context-unknown')}})()`);
 assert.deepEqual(readonly,{allDisabled:true,controls:11,input:true,stats:'轮次 — · 工具 — · 速度 — TPS',quota:['—%','—'],icons:['at-sign.svg','add.svg','mic.svg','send.svg'],unknown:true});
 const wide=await geometry();assert.ok(wide.shell<=780&&wide.input-wide.padding>=wide.line*3&&wide.authority<=wide.composer+1&&wide.bar>=wide.composerBottom-1);assert.ok(wide.controls.every(c=>c.h===32&&(!c.wide||c.narrow==='none')),JSON.stringify(wide));
 await evaluate('document.querySelectorAll(".composer-shell button").forEach(b=>b.click())');assert.equal(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").length'),0);
 await capture('readonly-composer.png');
 const {progress,...baseSnapshot}=snapshot;
 const active={...baseSnapshot,revision:2,status:'running',canSend:true,canAttach:true,canVoice:true,contextChoices:[{id:'literature-record',label:'已选文献'}],queueModes:['next_turn','after_completion'],agents:{currentId:'agent-a',choices:[{id:'agent-a',label:'ACP Agent'}]},models:{currentId:'model-a',choices:[{id:'model-a',label:'Research model'},{id:'model-b',label:'Second model'}]},thinking:{currentId:'high',choices:[{id:'high',label:'高'},{id:'low',label:'低'}]},policy:{mode:'scoped_auto',allowedModes:['manual','scoped_auto','reviewer'],rows:[{operation:'read',inside:true,outside:false,editable:true},{operation:'edit',inside:true,outside:false,editable:true},{operation:'execute',inside:true,outside:false,editable:true},{operation:'delete',inside:false,outside:false,editable:false}]},stats:{rounds:8,toolCalls:12,currentTps:42.12,read:34120,write:1880,quotaRemainingPercent:92,balance:{amount:12.34,currency:'CNY'},context:{used:53000,size:200000,conversation:24000}}};
 await push(active);await wait('document.querySelector(".toolbar-stats").textContent.includes("42.12")');
 assert.equal(await evaluate('document.querySelector(".toolbar-stats").textContent'),'轮次 8 · 工具 12 · 速度 42.12 TPS');
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".quota-control .wide-value")].map(n=>n.textContent)'),['92%','￥12.34']);
 assert.equal(await evaluate('document.querySelector(".composer-toolbar .ring").style.getPropertyValue("--used")'),'26.5%');
 await capture('live-composer.png');
 await evaluate('document.querySelector("[title=项目权限]").click()');await wait('!!document.querySelector(".policy-scope-grid")');
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".policy-scope-grid input")].map(n=>[n.checked,n.disabled])'),[[true,false],[false,false],[true,false],[false,false],[true,false],[false,false],[false,true],[false,true]]);
 await evaluate('document.querySelector("[aria-label=\'编辑 项目内\']").click()');
 assert.equal(await evaluate('document.querySelector("[aria-label=\'编辑 项目内\']").checked'),true);
 assert.deepEqual(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").at(-1).command'),{kind:'set_policy',operation:'edit',scope:'inside',enabled:false});
 await capture('policy-composer.png');
 await evaluate('document.querySelector("[title=项目权限]").click()');
 await evaluate('document.querySelector("[data-field=model]").click()');await wait('!!document.querySelector(".composer-toolbar [role=menu]")');
 await evaluate('[...document.querySelectorAll(".composer-toolbar [role=menu] button")].find(b=>b.textContent==="Second model").click()');
 assert.deepEqual(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").at(-1).command'),{kind:'choose',field:'model',id:'model-b'});
 await evaluate('document.querySelector("[aria-label=语音输入]").click()');assert.deepEqual(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").at(-1).command'),{kind:'voice_input'});
 await evaluate('(()=>{const i=document.querySelector("textarea");i.value="synthetic draft";i.dispatchEvent(new Event("input",{bubbles:true}));document.querySelector("[aria-label=发送]").click()})()');
 const submission=await evaluate('window.testIntents.filter(m=>m.type==="research.intent").at(-1)');assert.deepEqual(submission.command,{kind:'submit',text:'synthetic draft'});
 await push({...active,revision:3,canSend:false,canStop:true,submissionResult:{requestId:submission.requestId,accepted:true}});await wait('!!document.querySelector("[aria-label=暂停]")');
 assert.equal(await evaluate('document.querySelector("textarea").value'),'');
 await evaluate('document.querySelector("[aria-label=暂停]").click()');assert.deepEqual(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").at(-1).command'),{kind:'stop'});
 await call('Emulation.setDeviceMetricsOverride',{width:480,height:740,deviceScaleFactor:1,mobile:false});await pause(180);
 const narrow=await geometry();assert.ok(narrow.scroll<=narrow.viewport&&narrow.shell<=narrow.viewport&&narrow.input-narrow.padding>=narrow.line*3);assert.ok(narrow.controls.every(c=>c.h===32&&(!c.wide||c.wide==='none'&&c.narrow!=='none')),JSON.stringify(narrow));await capture('narrow-composer.png');
 const count=await evaluate('window.testIntents.filter(m=>m.type==="research.intent").length');
 // Production main-coordinator branch must retain the same disabled layout;
 // no write authority comes from a real historical identity alone.
 const main={projectId:snapshot.projectId,generation:'1',viewRevision:4,main:{conversationId:'00000000-0000-4000-8000-000000000003',revision:'1',phase:'closed',name:'合成协调者',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
 await evaluate('window.postMessage('+JSON.stringify({version:1,type:'research.coordinator.snapshot',snapshot:main})+',"*")');await wait('document.querySelector(".task-title").textContent.includes("合成协调者")');
 assert.equal(await evaluate('[...document.querySelectorAll(".composer-shell button")].every(b=>b.disabled)'),true);
 await evaluate('document.querySelectorAll(".composer-shell button").forEach(b=>b.click())');
 assert.equal(await evaluate('window.testIntents.filter(m=>m.type==="research.intent").length'),count);
 assert.deepEqual(errors,[]);assert.ok(requests.every(u=>u.startsWith(base+'/')||u==='about:blank'||u.startsWith('data:')),JSON.stringify(requests));
 console.log(JSON.stringify({productionEntry:true,readonly,wide,narrow,policyAndLiveIntents:true,coordinatorReadonly:true,externalRequests:0},null,2));
} finally {try{ws?.close()}catch{};if(browser){browser.kill();await Promise.race([new Promise(r=>browser.once('exit',r)),pause(1500)])}server.close();await rm(temporary,{recursive:true,force:true})}
