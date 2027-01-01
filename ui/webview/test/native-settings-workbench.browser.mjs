// Real Chromium canonical workbench DOM and actual pointer activation on
// the exact private URL, with an isolated CDP-fulfilled WebView2/GET double.
// No real Windows COM, registry, provider, native editor or mutation occurs.
import {spawn} from 'node:child_process';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const dist=fileURLToPath(new URL('../dist/',import.meta.url));
const profile=await mkdtemp(path.join(tmpdir(),'litshop-native-settings-workbench-'));
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const origin='https://litshop.localhost',entry=origin+'/browser.html';
const caps={version:1,readOnly:true,library:true,researchProgress:false};
const noActions={editRoles:false,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:false,editProfile:false,deleteProfile:false};
const profileRow={id:'fixture-profile',revision:3,name:'Reviewed fixture configuration',enabled:true,roles:['researcher']};
const item={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'Selected fixture paper',revision:'5'};
let viewRevision=0,readerRevision=0,settingsAvailable=true,browser,ws,next=0;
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
  const {requestId,request}=event;
  const url=new URL(request.url);let code=200,type='application/json',body;
  if(url.origin!==origin)throw Error('Unexpected remote request '+request.url);
  if(url.pathname.startsWith('/api/preview/')){
   const route=url.pathname.slice('/api/preview/'.length);calls.push({route,method:request.method,body:request.postData});
   if(route==='library/select'){
    assert.equal(request.method,'POST');assert.deepEqual(JSON.parse(request.postData),{itemId:item.id,revision:item.revision});
   }else{assert.equal(request.method,'GET');assert.equal(request.postData,undefined);}
   if(route==='capabilities')body=JSON.stringify({...caps,...(settingsAvailable?{agentSettingsRead:true}:{})});
   else if(route==='library')body=JSON.stringify({items:[item],hasMore:false});
   else if(route==='library/select'){
    readerRevision++;
    const suffix=String(readerRevision).padStart(12,'0');
    body=JSON.stringify({version:1,type:'library.snapshot',snapshot:{viewRevision:readerRevision,locale:'zh-CN',mode:'detail',items:[],selectedItemId:item.id,
     detail:{summary:item,creators:[],attachments:1,notes:0,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,
     nativeReader:{owner:'22222222-2222-4222-8222-'+suffix,viewRevision:readerRevision,itemId:item.id,itemRevision:item.revision,choices:[{handle:'33333333-3333-4333-8333-'+suffix,title:'Fixture.pdf',kind:'pdf'}],truncated:false}}});
   }
   else if(route==='agent/settings'){
    assert(settingsAvailable,'settings read without actual offered capability');
    viewRevision++;
    body=JSON.stringify({version:1,viewId:'11111111-1111-4111-8111-'+String(viewRevision).padStart(12,'0'),revision:viewRevision,locale:'zh-CN',
     profiles:[profileRow],mcpPresets:[{name:'Saved fixture MCP',kind:'outbound',state:'saved'}],
     ownerRules:[{level:'global',savedRevision:'1',rules:['Saved fixture rule']}],capabilities:noActions});
   }else throw Error('Unexpected read route '+route);
  }else{
   const name=url.pathname.slice(1);
   assert(/^(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_.-]+$/.test(name)&&!name.includes('..'));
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
   const emit=data=>{for(const listener of [...listeners])listener({data})};
   const webview={
    addEventListener(type,listener){if(type==='message')listeners.add(listener)},
    removeEventListener(type,listener){if(type==='message')listeners.delete(listener)},
    postMessage(message){
     posts.push({message,settingsOpen:!!document.querySelector('.browser-settings-dialog[open]')});
     if(message.type==='workbench.menu.read')queueMicrotask(()=>emit({version:1,type:'workbench.menu.capability',capability:{version:1,binding:'1'.repeat(64),revision:++revision,actions:['agent-settings']}}));
    }
   };
   const chrome=window.chrome??{};if(!window.chrome)Object.defineProperty(window,'chrome',{value:chrome,configurable:true});
   Object.defineProperty(chrome,'webview',{value:webview,configurable:true});
   window.fixtureSettings={emit,posts};
  }
 `});
 await call('Page.navigate',{url:entry});await wait('document.URL==='+JSON.stringify(entry)+'&&!!document.querySelector(".browser-workbench-body .shared-library-view")');
 const tools='[...document.querySelectorAll(".menu-trigger")].find(x=>x.textContent==="工具")';
 const choice='[...document.querySelectorAll(".popup [role=menuitem]")].find(x=>x.textContent==="Agent 配置")';
 const edit='[...document.querySelectorAll(".browser-settings-title button")].find(x=>x.textContent==="编辑配置")';
 const settingsReads=()=>calls.filter(c=>c.route==='agent/settings').length;
 const nativeEdits='window.fixtureSettings.posts.filter(x=>x.message.type==="workbench.menu.intent"&&x.message.action==="agent-settings")';
 const open=async()=>{await click(tools);await wait('!!('+choice+')&&!('+choice+').disabled');await click(choice);};
 await wait('!!document.querySelector(".shared-library-inspector .library-inspector-head")');
 await evaluate('window.fixtureSettings.emit({version:1,type:"workbench.reader.ready"})');
 await wait('!!document.querySelector(".library-reader-document")');
 const beforeOrdinary=readerRevision;
 await open();await wait('!!document.querySelector(".browser-settings-dialog[open] .agent-profile-row")');
 assert.equal(settingsReads(),1);assert.equal(await evaluate('!!document.querySelector(".library-reader-document")'),false,'settings read must retire old attachment aliases');assert.equal(await evaluate('document.querySelectorAll(".browser-settings-dialog").length'),1);
 assert.equal(await evaluate('document.querySelector(".agent-profile-name").textContent'),'Reviewed fixture configuration');
 assert.equal(await evaluate('!!document.querySelector(".agent-settings-add,.agent-settings-actions")'),false);
 await wait('!!('+edit+')&&!('+edit+').disabled');
 await evaluate('('+edit+').click()');assert.equal(await evaluate(nativeEdits+'.length'),0);
 // Ordinary local close restores only the exact same selected literature by
 // a new read; the previous opaque attachment choice is never replayed.
 await click('document.querySelector(".browser-settings-close")');
 await wait('!document.querySelector(".browser-settings-dialog")&&!!document.querySelector(".library-reader-document")');
 assert(readerRevision>beforeOrdinary,'fresh exact selected-item read required on ordinary close');
 assert.equal(await evaluate('window.fixtureSettings.posts.some(x=>x.message.type==="workbench.reader.intent")'),false,'no automatic attachment open');
 await open();await wait('!!document.querySelector(".browser-settings-dialog[open] .agent-profile-row")');
 assert.equal(settingsReads(),2);assert.equal(await evaluate('!!document.querySelector(".library-reader-document")'),false);
 const beforeClear=readerRevision;
 await evaluate('window.fixtureSettings.emit({version:1,type:"workbench.settings.clear"})');
 await wait('!document.querySelector(".browser-settings-dialog")');assert.equal(settingsReads(),2);
 await pause(100);assert.equal(readerRevision,beforeClear,'physical clear must not run ordinary close restore');
 // Real explicit next menu activation obtains a new actual capability.
 await click(tools);await wait('!!('+choice+')&&!('+choice+').disabled');
 for(let i=0;i<100&&calls.filter(c=>c.route==='capabilities').length<2;i++)await pause(20);
 assert(calls.filter(c=>c.route==='capabilities').length>=2);await pause(100);
 await click(choice);await wait('!!document.querySelector(".browser-settings-dialog[open] .agent-profile-row")');
 assert.equal(settingsReads(),3);
 await wait('!!('+edit+')&&!('+edit+').disabled');
 const readPosts=await evaluate('window.fixtureSettings.posts.filter(x=>x.message.type==="workbench.menu.read").length');
 await click(edit);await wait(nativeEdits+'.length===1');
 const dispatched=await evaluate(nativeEdits+'[0]');
 assert.equal(dispatched.settingsOpen,false,'close/retire canonical dialog before actual native action');
 assert.equal(dispatched.message.action,'agent-settings');
 assert.equal(await evaluate('window.fixtureSettings.posts.filter(x=>x.message.type==="workbench.menu.read").length'),readPosts+1,'fresh native menu capability requested');
 assert.equal(await evaluate('!!document.querySelector(".browser-settings-dialog")'),false);
 // Actual capability absent: preserve original editable native menu handler.
 settingsAvailable=false;
 await evaluate('window.fixtureSettings.emit({version:1,type:"workbench.settings.clear"})');
 await click(tools);await wait('!!('+choice+')&&!('+choice+').disabled');
 for(let i=0;i<100&&calls.filter(c=>c.route==='capabilities').length<3;i++)await pause(20);
 assert(calls.filter(c=>c.route==='capabilities').length>=3);await pause(100);
 await click(choice);await wait(nativeEdits+'.length===2');
 assert.equal(settingsReads(),3,'no read without actual capability');
 assert.equal(await evaluate('!!document.querySelector(".browser-settings-dialog")'),false);
 assert.deepEqual(errors,[]);
 console.log('Real Chromium controlled private native workbench: actual pointer→same read-only settings modal, ordinary close exact reader restoration, exact clear/reopen, fresh native edit action19 after dialog close, absent-cap real handler fallback. No Windows COM/editor or mutation claim.');
}finally{ws?.close();browser?.kill();await pause(150);await rm(profile,{recursive:true,force:true,maxRetries:3});}
