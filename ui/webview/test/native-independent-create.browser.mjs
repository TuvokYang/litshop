// Actual canonical Chromium sidebar with a controlled private native host
// double. Trusted pointer activation; no real COM, creation or provider.
// The catalog changes only when the controlled durable event is emitted.
import {spawn} from 'node:child_process';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const dist=fileURLToPath(new URL('../dist/',import.meta.url));
const profile=await mkdtemp(path.join(tmpdir(),'litshop-native-independent-create-'));
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const origin='https://litshop.localhost',entry=origin+'/browser.html';
const caps={version:1,readOnly:true,library:true,researchProgress:true,independentChatRead:true};
const prior={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'旧对话',revision:'5',messageCount:0,workspaceReady:true};
const created={id:'421e1794-9eeb-4f19-b41a-1aa1ac00c499',title:'新保存对话',revision:'1',messageCount:0,workspaceReady:true};
let catalog=[prior],browser,ws,next=0;
const calls=[],errors=[];
const contentType={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml','.png':'image/png','.woff2':'font/woff2','.woff':'font/woff'};
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-extensions','--no-first-run','--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:'ignore'});
 let port;for(let i=0;i<150;i++){try{port=Number((await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(port)break}catch{}await pause(50)}
 assert(port,'isolated Chromium devtools unavailable');
 const pages=await(await fetch('http://127.0.0.1:'+port+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);
 await new Promise((resolve,reject)=>{ws.addEventListener('open',resolve,{once:true});ws.addEventListener('error',reject,{once:true})});
 const pending=new Map();
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++next;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const handle=async event=>{
  const {requestId,request}=event,url=new URL(request.url);let code=200,type='application/json',body;
  assert.equal(url.origin,origin);
  if(url.pathname.startsWith('/api/preview/')){
   const route=url.pathname.slice('/api/preview/'.length);calls.push({route,method:request.method,body:request.postData});
   if(route==='clear'){assert.equal(request.method,'POST');assert.deepEqual(JSON.parse(request.postData),{view:'library'});body=JSON.stringify({ok:true});}
   else{assert.equal(request.method,'GET');assert.equal(request.postData,undefined);
    if(route==='capabilities')body=JSON.stringify(caps);
    else if(route==='library')body=JSON.stringify({items:[],hasMore:false});
    else if(route==='research')body=JSON.stringify({projects:[],hasMore:false});
    else if(route==='chats')body=JSON.stringify({chats:catalog,hasMore:false});
    else throw Error('Unexpected read route '+route);
   }
  }else{
   const name=url.pathname.slice(1);assert(/^(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_.-]+$/.test(name)&&!name.includes('..'));
   type=contentType[path.extname(name)]??'application/octet-stream';
   try{body=await readFile(path.join(dist,name))}catch{code=404;body='Not found'}
  }
  await call('Fetch.fulfillRequest',{requestId,responseCode:code,responseHeaders:[{name:'Content-Type',value:type},{name:'Cache-Control',value:'no-store'}],body:Buffer.from(body).toString('base64')});
 };
 ws.addEventListener('message',e=>{const m=JSON.parse(e.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p?.reject(Error(m.error.message)):p?.resolve(m.result);}
  else if(m.method==='Fetch.requestPaused')void handle(m.params).catch(error=>{errors.push(String(error));void call('Fetch.failRequest',{requestId:m.params.requestId,errorReason:'Failed'}).catch(()=>{});});
  else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 const wait=async expression=>{for(let i=0;i<180;i++){if(await evaluate(expression))return;await pause(25)}throw Error('Timeout: '+expression)};
 const click=async expression=>{
  const pos=await evaluate('(()=>{const e='+expression+';if(!e||e.disabled)return null;const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()');assert(pos,'Expected enabled actual target '+expression);
  await call('Input.dispatchMouseEvent',{type:'mousePressed',...pos,button:'left',clickCount:1});
  await call('Input.dispatchMouseEvent',{type:'mouseReleased',...pos,button:'left',clickCount:1});
 };
 await call('Page.enable');await call('Runtime.enable');await call('Fetch.enable',{patterns:[{urlPattern:origin+'/*',requestStage:'Request'}]});
 await call('Emulation.setDeviceMetricsOverride',{width:1240,height:780,deviceScaleFactor:1,mobile:false});
 await call('Page.addScriptToEvaluateOnNewDocument',{source:`
  {const listeners=new Set(),posts=[];let revision=0;
   const fixture={createAllowed:false,posts,emit:data=>{for(const listener of [...listeners])listener({data})}};
   const webview={addEventListener(type,listener){if(type==='message')listeners.add(listener)},removeEventListener(type,listener){if(type==='message')listeners.delete(listener)},
    postMessage(message){
     posts.push(message);
     if(message.type==='workbench.menu.read')queueMicrotask(()=>fixture.emit({version:1,type:'workbench.menu.capability',capability:{version:1,binding:'1'.repeat(64),revision:++revision,actions:fixture.createAllowed?['new-independent-chat']:[]}}));
    }};
   const chrome=window.chrome??{};if(!window.chrome)Object.defineProperty(window,'chrome',{value:chrome,configurable:true});
   Object.defineProperty(chrome,'webview',{value:webview,configurable:true});window.fixtureCreate=fixture;
  }
 `});
 await call('Page.navigate',{url:entry});await wait('document.URL==='+JSON.stringify(entry)+'&&!!document.querySelector(".shared-library-view")');
 await click('document.querySelector(".browser-nav-item[aria-label=研究]")');
 await wait('!!document.querySelector(".browser-tree-row[aria-label=旧对话]")');
 const plus='document.querySelector(".browser-chat-heading button[aria-label=新建对话]")',intents='window.fixtureCreate.posts.filter(x=>x.type==="workbench.menu.intent")';
 await pause(80);assert.equal(await evaluate('!!('+plus+')'),false,'no actual capability, no plus');
 await evaluate('window.fixtureCreate.createAllowed=true;window.fixtureCreate.emit({version:1,type:"workbench.task.ready"})');
 await wait('!!('+plus+')&&!('+plus+').disabled');
 await evaluate('('+plus+').click()');assert.equal(await evaluate(intents+'.length'),0,'script click is not owner activation');
 await click(plus);await wait(intents+'.length===1');
 const actual=await evaluate(intents+'[0]');
 assert.equal(actual.action,'new-independent-chat');assert.deepEqual(Object.keys(actual).sort(),['version','type','binding','revision','requestId','action'].sort());
 assert.equal(await evaluate('!!('+plus+')'),false,'consumed capability removes the existing sidebar button');
 const before=calls.filter(x=>x.route==='chats').length;
 await evaluate('window.fixtureCreate.emit('+JSON.stringify({version:1,type:'workbench.menu.result',binding:actual.binding,revision:actual.revision,requestId:actual.requestId,outcome:'handler-returned'})+')');
 await pause(80);assert.equal(calls.filter(x=>x.route==='chats').length,before,'handler return alone is not a created row');
 assert.equal(await evaluate('!!document.querySelector(".browser-tree-row[aria-label=新保存对话]")'),false);
 catalog=[created,prior];
 await evaluate('window.fixtureCreate.emit({version:1,type:"workbench.independent.created"})');
 await wait('!!document.querySelector(".browser-tree-row[aria-label=新保存对话]")');
 assert(calls.filter(x=>x.route==='chats').length>before);assert.equal(calls.some(x=>x.route==='chats/create'||x.route==='chats/read'),false);
 assert.equal(await evaluate(intents+'.length'),1);
 assert.equal(await evaluate('window.fixtureCreate.posts.some(x=>x.type==="workbench.task.select"||x.type==="workbench.task.intent")'),false);
 assert.equal(await evaluate('!!document.querySelector(".browser-tree-row[aria-label=新保存对话].selected")'),false);
 assert.deepEqual(errors,[]);console.log('Canonical sidebar actual Chromium: capability, trusted exact click, durable no-ID list refresh; no optimistic row or native navigation.');
}finally{ws?.close();browser?.kill();await pause(150);await rm(profile,{recursive:true,force:true,maxRetries:3});}
