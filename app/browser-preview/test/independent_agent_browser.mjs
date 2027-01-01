// Real Chromium DOM acceptance for the isolated ordinary ACP owner listener.
// Run after npm run build with LITSHOP_PREVIEW_TEST_DAEMON set to a reviewed
// daemon binary. No general browser route or provider is enabled.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:net';
import {mkdtemp,realpath,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {randomUUID} from 'node:crypto';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
const here=path.dirname(fileURLToPath(import.meta.url)),daemon=process.env.LITSHOP_PREVIEW_TEST_DAEMON;
if(!daemon)throw Error('Reviewed standalone fixture daemon required');
const chromium=process.env.CHROMIUM??'/usr/bin/chromium';
// Fail immediately when a configured browser wrapper has lost its executable.
await new Promise((resolve,reject)=>{const p=spawn(chromium,['--version'],{stdio:['ignore','ignore','ignore']});p.once('error',reject);p.once('close',code=>code===0?resolve():reject(Error('Chromium executable unavailable')))});
const parent=await realpath(await mkdtemp(path.join(tmpdir(),'litshop-independent-browser-')));
const chromeProfile=await mkdtemp(path.join(process.env.CHROMIUM_PROFILE_TMPDIR??tmpdir(),'litshop-isolated-chromium-'));
const fixtureRoot=path.join(parent,'litshop-independent-agent-fixture-'+randomUUID());
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const port=async()=>{const s=createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const n=s.address().port;await new Promise(r=>s.close(r));return n};
const httpPort=await port(),cdpPort=await port(),base='http://127.0.0.1:'+httpPort;
let server,browser,ws,command=0,errors=[],failed=[],pending=new Map();
const until=async(fn,what)=>{for(let i=0;i<180;i++){try{const r=await fn();if(r)return r}catch{}await pause(100)}throw Error('Timed out: '+what)};
const stop=async p=>{if(!p||p.exitCode!==null||p.signalCode!==null)return;await new Promise(resolve=>{const kill=setTimeout(()=>p.kill('SIGKILL'),15000);p.once('close',()=>{clearTimeout(kill);resolve()});p.kill('SIGTERM')})};
try{
 server=spawn(process.execPath,[path.join(here,'../dist/independent-agent-server.cjs')],{stdio:['ignore','ignore','ignore'],env:{LITSHOP_DEV_INDEPENDENT_AGENT:'1',LITSHOP_PREVIEW_DAEMON:await realpath(daemon),LITSHOP_INDEPENDENT_FIXTURE_ROOT:fixtureRoot,LITSHOP_INDEPENDENT_PORT:String(httpPort)}});
 const token=await until(async()=>{const t=await readFile(path.join(fixtureRoot,'webview-session.token'),'utf8');return /^[a-f0-9]{64}$/.test(t)?t:undefined},'owner token');
 browser=spawn(chromium,['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--disk-cache-size=1024','--remote-debugging-port='+cdpPort,'--user-data-dir='+chromeProfile,'about:blank'],{stdio:['ignore','ignore','ignore']});
 const endpoint=await until(async()=>(await(await fetch('http://127.0.0.1:'+cdpPort+'/json/list')).json()).find(t=>t.type==='page')?.webSocketDebuggerUrl,'Chromium CDP');
 ws=new WebSocket(endpoint);await new Promise((resolve,reject)=>{ws.addEventListener('open',resolve,{once:true});ws.addEventListener('error',reject,{once:true})});
 ws.addEventListener('message',event=>{const m=JSON.parse(event.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p?.reject(Error(m.error.message)):p?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails.text);else if(m.method==='Network.responseReceived'&&m.params.response.url.startsWith(base)&&m.params.response.status>=400)failed.push(m.params.response.status+' '+new URL(m.params.response.url).pathname)});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++command;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error('Browser evaluation failed');return r.result.value};
 await call('Runtime.enable');await call('Page.enable');await call('Network.enable');await call('Emulation.setDeviceMetricsOverride',{width:1440,height:900,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/#'+token});
 const status=()=>evaluate("document.querySelector('#agent-phase')?.textContent");
 const button=label=>evaluate(`(()=>{const b=[...document.querySelectorAll('button')].find(x=>x.textContent===${JSON.stringify(label)}||x.getAttribute('aria-label')===${JSON.stringify(label)});if(!b||b.disabled)return false;b.click();return true})()`);
 const input=async text=>{await evaluate("document.querySelector('textarea').focus()");await call('Input.insertText',{text})};
 await until(()=>evaluate("!!document.querySelector('.independent-chat textarea')"),'standalone chat mounted');
 assert.equal(await evaluate("location.hash"),'');assert.match(await status(),/未连接/);
 assert.equal(await button('连接'),true);
 await until(async()=>await status()==='就绪','ready');
 const literal='Actual browser test 中文';
 await input(literal);assert.equal(await button('发送'),true);
 await until(()=>evaluate("!!document.querySelector('[aria-label=暂停]:not(:disabled)')"),'real stream acknowledgement');
 await until(async()=>await status()==='就绪','complete');
 const first=await evaluate("[...document.querySelectorAll('.conversation .message-body')].map(x=>x.textContent.trimEnd())");
 assert.equal(first.length,2);assert.equal(first[0],literal);assert(first[1].includes(literal));
 const size=await evaluate("(()=>{const c=document.querySelector('.composer-shell').getBoundingClientRect(),p=document.querySelector('.conversation-pane').getBoundingClientRect(),u=document.querySelector('.message.human').getBoundingClientRect(),a=document.querySelector('.message.api-result').getBoundingClientRect();return {composer:c.width,pane:p.width,aligned:Math.abs(c.left-p.left)<1,user:u.width,api:a.width}})()");
 assert(size.composer<=781&&size.pane<=781&&size.aligned&&size.user<=size.pane*.7+2&&size.api<=size.pane*.9+2,JSON.stringify(size));
 if(process.env.EVIDENCE_DIR){await mkdir(process.env.EVIDENCE_DIR,{recursive:true});const screenshot=await call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});await writeFile(path.join(process.env.EVIDENCE_DIR,'independent-agent-browser.png'),Buffer.from(screenshot.data,'base64'))}
 await input('cancel exact browser turn');assert.equal(await button('发送'),true);
 await until(()=>evaluate("!!document.querySelector('[aria-label=暂停]:not(:disabled)')"),'second actual peer acknowledgement');
 assert.equal(await button('暂停'),true);await until(async()=>(await status()).includes('已暂停'),'cancelled');
 assert.equal(await button('关闭'),true);await until(async()=>(await status()).includes('已关闭'),'closed and history saved');
 const saved=await evaluate("[...document.querySelectorAll('.conversation .message-body')].map(x=>x.textContent.trimEnd())");
 assert(saved.includes(literal)&&saved.includes('cancel exact browser turn'));
 assert.equal(await button('连接'),true);await until(async()=>await status()==='就绪','reopen new epoch');
 assert.deepEqual(await evaluate("[...document.querySelectorAll('.conversation .message-body')].map(x=>x.textContent.trimEnd())"),saved);
 assert.equal(await evaluate("document.querySelectorAll('.task-head, .research-board, .role-icon').length"),0);
 assert.deepEqual(errors,[]);assert.deepEqual(failed,[]);
 console.log('PASS: real Chromium ordinary chat, actual RPC and SQLite history, connect/send/stop/close/reopen, shared composer width '+size.composer+'px, no DAG/role UI.');
}finally{ws?.close();await stop(browser);await stop(server);await rm(parent,{recursive:true,force:true});await rm(chromeProfile,{recursive:true,force:true})}
