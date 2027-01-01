// Optional real Chromium shared-renderer test. Controlled read projections
// through HTTP-style and injected IPC host doubles; not an OS embedding or
// real daemon acceptance. Both mounts execute the actual production DOM.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const dist=fileURLToPath(new URL('../dist/',import.meta.url)),profile=await mkdtemp(path.join(tmpdir(),'litshop-native-host-dom-'));
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const source=`
import {mountBrowserWorkbench} from './browser.js';
import {BrowserReadHost} from './browser-host.js';
import {mountNativeReadWorkbench} from './native-workbench.js';
const root=document.getElementById('browser-root'),scope='a'.repeat(64);
const id='321e1794-9eeb-4f19-b41a-1aa1ac00c498',task='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const caps={version:1,readOnly:true,library:true,researchProgress:true};
const project={id,name:'Reviewed fixture',generation:'3'};
const snapshot={projectId:id,taskId:id,revision:8,taskTitle:project.name,status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:project.name,taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:task,title:'Actual fixture task',status:'pending',todoCounts:{done:0,total:0}}]}};
const replies={'capabilities':caps,'library':{items:[],hasMore:false},'research':{projects:[project],hasMore:false},'research/select':{version:1,type:'research.snapshot',snapshot},'clear':{ok:true},'assets-version':{version:1,cssRevision:scope,jsRevision:scope}};
const answer=route=>{if(!Object.hasOwn(replies,route))throw Error('unexpected route '+route);return replies[route]};
const fixtureFetch=async(url,init)=>Response.json(answer(url.slice('/api/preview/'.length)));
const check=()=>{const out={};for(const selector of ['.browser-header','.browser-nav','.browser-sidebar','.browser-global-status','.browser-content']){const n=root.querySelector(selector);if(!n)throw Error('missing canonical DOM '+selector);const r=n.getBoundingClientRect();out[selector]={html:n.outerHTML,bounds:[r.x,r.y,r.width,r.height]}};return out};
const wait=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20))}throw Error('timeout')};
const visit=async mounted=>{await mounted.ready;const library=check();await mounted.workbench.switchMode('research');root.querySelector('.browser-project-row .browser-tree-row').click();await wait(()=>root.querySelector('[data-board-node]'));const research=check();return {library,research}};
try{
 const normal=mountBrowserWorkbench(root,new BrowserReadHost(fixtureFetch));
 const before=await visit(normal);normal.workbench.dispose();
 if(root.children.length)throw Error('preview DOM not retired');
 const protocolRequests=[];
 const protocol=mountBrowserWorkbench(root,BrowserReadHost.nativeRead(async(url,init)=>{protocolRequests.push(url);return fixtureFetch(url,init)}));
 const custom=await visit(protocol);await new Promise(r=>setTimeout(r,1600));protocol.workbench.dispose();
 if(root.children.length||protocolRequests.some(r=>r.endsWith('/assets-version')))throw Error('custom protocol read lifecycle');
 let receiver,closed=false;const requests=[];
 const port={subscribe(fn){receiver=fn;return()=>{closed=true}},send(message){if(message.type!=='workbench.read.request')return;requests.push(message.route);queueMicrotask(()=>receiver({version:1,type:'workbench.read.reply',scope,requestId:message.requestId,route:message.route,status:200,json:JSON.stringify(answer(message.route))}))}};
 const native=mountNativeReadWorkbench(root,port,scope);const after=await visit(native);native.dispose();
 if(!closed||root.children.length||requests.includes('assets-version'))throw Error('native owner lifecycle');
 // The same bell can render an explicitly installed owner projection. The
 // controlled host here holds responses to prove no optimistic inbox mutation.
 const notificationScope='b'.repeat(64),epoch='1',entry={id:'0',source:'index',severity:'warning',code:'clear-index-warning',time:1700000000000,unread:true};
 let notice={version:1,scope:notificationScope,epoch,revision:'1',open:false,muted:false,badge:'warning',transientId:'0',entries:[entry]};
 let notifyResolve,noticeClosed=false;const notificationIntents=[];
 const notifyPort={scope:notificationScope,epoch,subscribe(){return()=>{noticeClosed=true}},read:async()=>notice,action(intent){notificationIntents.push(intent);return new Promise(resolve=>{notifyResolve=resolve})}};
 const mounted=mountBrowserWorkbench(root,BrowserReadHost.nativeRead(fixtureFetch),'native-read',notifyPort);await mounted.ready;
 await wait(()=>root.querySelector('.browser-notification')?.dataset.severity==='warning');
 root.querySelector('.browser-notification').click();
 if(root.querySelector('.browser-notification-history')||notificationIntents[0]?.command.kind!=='toggle')throw Error('optimistic notification toggle');
 notice={...notice,revision:'2',open:true,badge:'normal',transientId:null,entries:[{...entry,unread:false}]};notifyResolve(notice);
 await wait(()=>root.querySelector('.browser-notification-row'));
 if(!root.querySelector('.browser-notification-row').textContent.includes('索引'))throw Error('missing actual source');
 root.querySelector('[data-notification-action="clear"]').click();
 if(root.querySelectorAll('.browser-notification-row').length!==1||notificationIntents[1]?.revision!=='2')throw Error('optimistic notification clear');
 notice={...notice,revision:'3',entries:[]};notifyResolve(notice);
 await wait(()=>root.querySelector('.browser-notification-empty'));mounted.workbench.dispose();if(!noticeClosed)throw Error('notification owner leak');
 window.fixtureResult={before,custom,after,requests,protocolRequests,notificationIntents};
}catch(error){window.fixtureError=String(error)}
`;
const html=(await readFile(path.join(dist,'browser.html'),'utf8')).replace('id="browser-root"','id="browser-root" data-litshop-native-host').replace('src="browser.js"','src="native-test-fixture.js"');
const types={'.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
 const name=req.url?.slice(1);
 if(name==='native-test.html')return res.writeHead(200,{'Content-Type':'text/html'}).end(html);
 if(name==='native-test-fixture.js')return res.writeHead(200,{'Content-Type':'text/javascript'}).end(source);
 if(!name||!(/^(?:icons\/)?[a-zA-Z0-9_.-]+$/).test(name)||name.includes('..')||!types[path.extname(name)])return res.writeHead(404).end();
 try{res.writeHead(200,{'Content-Type':types[path.extname(name)]}).end(await readFile(path.join(dist,name)))}catch{res.writeHead(404).end()}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
let browser,ws,seq=0;
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--disable-background-networking','--disable-extensions','--no-first-run','--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:'ignore'});
 let debug;for(let i=0;i<100;i++){try{debug=Number((await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(debug)break}catch{}await pause(50)}
 assert(debug,'Actual Chromium CDP not available');
 const pages=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);
 await new Promise((ok,no)=>{ws.addEventListener('open',ok,{once:true});ws.addEventListener('error',no,{once:true})});
 const pending=new Map(),errors=[];
 ws.addEventListener('message',event=>{const m=JSON.parse(event.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p.reject(Error(m.error.message)):p.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 await call('Page.enable');await call('Runtime.enable');await call('Emulation.setDeviceMetricsOverride',{width:1240,height:780,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/native-test.html'});
 let result;for(let i=0;i<200;i++){const error=await evaluate('window.fixtureError');if(error)throw Error(error);result=await evaluate('window.fixtureResult');if(result)break;await pause(50)}
 assert(result,'shared renderer did not mount');
 for(const mode of ['library','research']){const normal=result.before[mode],native=result.custom[mode],ipc=result.after[mode];for(const selector of ['.browser-header','.browser-nav','.browser-sidebar','.browser-content'])assert.deepEqual(native[selector],normal[selector]);assert.deepEqual(native['.browser-global-status'].bounds,normal['.browser-global-status'].bounds);assert(native['.browser-global-status'].html.includes('data-notification-availability="unavailable"'));assert(!native['.browser-global-status'].html.includes('data-severity="normal"'));assert.deepEqual(ipc,native);}assert(result.after.research['.browser-content'].html.includes('research-board-card'));assert.deepEqual(errors,[]);
 console.log('Real Chromium same shared header/navigation/sidebars/status/board DOM and bounds; explicit read IPC lifecycle. Controlled host doubles, not native SDK.');
}finally{ws?.close();browser?.kill();await new Promise(r=>server.close(r));await pause(150);await rm(profile,{recursive:true,force:true,maxRetries:3})}
