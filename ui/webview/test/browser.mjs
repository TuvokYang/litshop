// Optional Chromium integration test. Starts and stops its own local test
// server; not the published gallery or inspection server.
import { spawn } from 'node:child_process';
import { mkdtemp, writeFile, mkdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
const delay=(ms)=>new Promise(r=>setTimeout(r,ms));
const temporary=await mkdtemp(path.join(tmpdir(),'litshop-webview-chrome-'));
const evidence=process.env.EVIDENCE_DIR??temporary;await mkdir(evidence,{recursive:true});
const port=Number(process.env.TEST_PORT??4176),debug=Number(process.env.CDP_PORT??9241),base='http://127.0.0.1:'+port;
const server=spawn(process.execPath,['serve.mjs'],{env:{...process.env,PORT:String(port),HOST:'127.0.0.1',LITSHOP_LEGACY_COMPONENT_TEST:'1'},stdio:['ignore','pipe','pipe']});
let browser,ws,cmd=0,errors=[],network=[];
try{
  for(let i=0;i<50;i++){try{if((await fetch(base+'/preview.html')).ok)break}catch{}await delay(100)}
  assert.ok((await fetch(base+'/preview.html')).ok,'fixture server reachable');
  browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-component-update','--disable-extensions','--no-first-run','--disk-cache-size=1024','--remote-debugging-port='+debug,'--user-data-dir='+temporary,'about:blank'],{stdio:['ignore','ignore','ignore']});
  let endpoint;
  for(let i=0;i<100;i++){try{const list=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();endpoint=list.find(t=>t.type==='page')?.webSocketDebuggerUrl;if(endpoint)break}catch{}await delay(100)}
  assert.ok(endpoint,'Chromium CDP available');ws=new WebSocket(endpoint);await new Promise((resolve,reject)=>{ws.addEventListener('open',resolve,{once:true});ws.addEventListener('error',reject,{once:true})});
  const pending=new Map();
  ws.addEventListener('message',event=>{const m=JSON.parse(event.data);if(m.id){const call=pending.get(m.id);pending.delete(m.id);if(m.error)call?.reject(Error(m.error.message));else call?.resolve(m.result)}else if(m.method==='Runtime.exceptionThrown')errors.push(JSON.stringify(m.params.exceptionDetails));else if(m.method==='Network.requestWillBeSent')network.push(m.params.request.url)});
  const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++cmd;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
  const evaluate=async(expression)=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
  const capture=async(name)=>{const png=await call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});await writeFile(path.join(evidence,name),Buffer.from(png.data,'base64'))};
  const wait=async(expr)=>{for(let i=0;i<80;i++){if(await evaluate(expr))return;await delay(50)}throw Error('Wait failed '+expr)};
  await call('Page.enable');await call('Runtime.enable');await call('Network.enable');
  await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
  await call('Page.navigate',{url:base+'/preview.html'});await wait("!!document.querySelector('.composer textarea')");
  const bounds=await evaluate(`(()=>{const c=document.querySelector('.conversation'),u=c.querySelector('[data-kind="coordinator_input"]'),a=c.querySelector('[data-kind="api_result"]'),i=document.querySelector('textarea');return {column:c.clientWidth,user:u.offsetWidth,api:a.offsetWidth,input:i.offsetHeight,fixture:document.body.textContent.includes('合成测试数据')}})()`);
  assert.equal(await evaluate("document.querySelectorAll('.artifact-receipt-row button').length"),1);assert.equal(await evaluate("!!document.querySelector('.composer-input-actions [aria-label=语音输入]')"),true);assert.equal(await evaluate("document.querySelector('.toolbar-stats').textContent"),'轮次 8 · 工具 12 · 速度 42.12 TPS');assert.equal(await evaluate("document.querySelector('.composer-toolbar').textContent.includes('￥12.34')"),true);
  assert.ok(bounds.column<=780&&bounds.user<=bounds.column*.70+2&&bounds.api<=bounds.column*.90+2&&bounds.input>=72&&bounds.fixture,JSON.stringify(bounds));
  await capture('desktop.png');
  // Only the labeled fixture supplies a simulated native handle. No URI or
  // actual filesystem is used by the WebView.
  await evaluate("document.querySelector('.artifact-link').click()");
  await wait("document.querySelector('.permission-card')?.textContent.includes('仅验收宿主意图')");
  await evaluate("document.querySelector('.permission-card button').click()");await wait("!document.querySelector('.permission-card')");

  const rect=await evaluate("document.querySelector('.composer-shell').getBoundingClientRect().y");
  await evaluate("document.querySelector('[aria-label=研究进度]').click()");
  await wait("!!document.querySelector('.progress-overlay [role=list]')");
  const overlay=await evaluate("(()=>{const panel=document.querySelector('.progress-overlay'),rows=[...panel.querySelectorAll('[role=listitem]')],head=rows[0].querySelector('.todo-record-head').getBoundingClientRect(),times=rows[0].querySelector('.todo-time').getBoundingClientRect();return {y:document.querySelector('.composer-shell').getBoundingClientRect().y,rows:rows.length,timesBelow:times.top>=head.bottom-1,text:panel.innerText,overflow:panel.scrollWidth-panel.clientWidth}})()");
  assert.ok(overlay.timesBelow && overlay.overflow<=1 && overlay.text.includes('轮次 2') && overlay.text.includes('工具 4') && overlay.text.includes('已替换为核验过的版本'),JSON.stringify(overlay));
  assert.ok(Math.abs(overlay.y-rect)<1&&overlay.rows===5,JSON.stringify(overlay));await capture('progress.png');
  await evaluate("document.querySelector('[aria-label=研究进度]').click()");
  await evaluate("(()=>{const i=document.querySelector('textarea');i.value='受控验收输入';i.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('[aria-label=发送]').click()})()");
  await wait("document.querySelector('.conversation').textContent.includes('受控验收输入') && !!document.querySelector('[aria-label=暂停]')");
  assert.equal(await evaluate("document.querySelector('textarea').value"),'');
  await evaluate("document.querySelector('[aria-label=暂停]').click()");await wait("!!document.querySelector('[aria-label=发送]')");
  await evaluate("document.querySelector('[title=项目权限]').click()");await wait("!!document.querySelector('.policy-scope-grid')");
  await evaluate(`document.querySelector('[aria-label="编辑 项目内"]').click()`);await wait(`!document.querySelector('[aria-label="编辑 项目内"]').checked`);
  await capture('permission.png');
  await evaluate("document.querySelector('[title=项目权限]').click()");
  await call('Emulation.setDeviceMetricsOverride',{width:480,height:740,deviceScaleFactor:1,mobile:false});await delay(200);
  const narrow=await evaluate("({width:document.documentElement.clientWidth,scrollWidth:document.documentElement.scrollWidth,input:document.querySelector('textarea').offsetHeight,shell:document.querySelector('.composer-shell').getBoundingClientRect().width})");
  assert.ok(narrow.scrollWidth<=narrow.width&&narrow.shell<=narrow.width&&narrow.input>=72,JSON.stringify(narrow));await capture('narrow.png');
  await call('Page.navigate',{url:base+'/index.html'});await wait("document.readyState==='complete' && document.title==='Litshop'");
  assert.equal(await evaluate("document.querySelector('#workspace').childElementCount"),0);
  // Actual production class, explicit synthetic host injection in this test only.
  const readonlySnapshot={projectId:'test-project',taskId:'test-project',revision:1,taskTitle:'研究',status:'pending',todos:[{id:'todo-a',title:'核对方法',status:'invalidated',invalidatedMs:2000,effectiveWork:{coverage:'partial',measuredMs:1000,observedIntervals:1,clockEpochs:1,agentTimeUnknown:true}}],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:'研究',taskCounts:{done:1,total:2},todoCounts:{done:1,total:4},transcriptAvailable:false,canSelectTask:true,tasks:[{id:'x',title:'子任务',status:'interrupted',todoCounts:{done:1,total:2}}]}};
  assert.equal(await evaluate(`(async()=>{const {ResearchView}=await import('./research-view.js');const root=document.getElementById('workspace');window.testIntents=[];const v=new ResearchView(root,{send:i=>window.testIntents.push(i)});return v.applyHostMessage({version:1,type:'research.snapshot',snapshot:${JSON.stringify(readonlySnapshot)}})})()`),true);
  // Read-only opens on Work with a disabled composer. History is under Activity;
  // opening it must not send an agent command or reveal writable controls.
  assert.equal(await evaluate("document.querySelectorAll('.artifact-receipt-row button').length"),0);
  assert.equal(await evaluate("document.querySelector('.composer textarea')?.readOnly"),true);
  await evaluate("[...document.querySelectorAll('[role=tab]')].find(t=>t.textContent==='活动').click()");
  await wait("!!document.querySelector('.recorded-progress')");
  const read=await evaluate("({content:document.querySelector('.recorded-progress').innerText,messages:document.querySelectorAll('.message').length})");
  assert.ok(read.content.includes('中断') && read.content.includes('失效') && read.content.includes('核对方法') && read.content.includes('（部分）') && !read.messages,JSON.stringify(read));
  await evaluate("document.querySelector('.projection-task-tree button').click()");assert.equal(await evaluate("window.testIntents[0].command.taskId"),'x');await capture('readonly-progress.png');

  await call('Page.navigate',{url:base+'/library-preview.html'});await wait("document.querySelectorAll('.lit-row').length===3");
  const lit=await evaluate("({fields:[...document.querySelectorAll('.shared-library-inspector dt')].map(e=>e.textContent),counts:document.querySelectorAll('.library-count').length,values:document.querySelector('.shared-library-inspector dl').textContent,fixture:document.body.textContent.includes('合成测试数据')})");
  assert.ok(lit.fixture&&lit.counts===3&&lit.values.includes('期刊论文')&&!lit.values.includes('journalArticle')&&lit.fields.includes('DOI')&&!lit.fields.includes('URL')&&!lit.fields.includes('出版物'),JSON.stringify(lit));
  await evaluate("document.querySelector('.library-add-menu>button').click()");await wait("!!document.querySelector('.library-add-menu [role=menuitem]')");
  assert.ok(await evaluate("[...document.querySelectorAll('.library-add-menu [role=menuitem]')].some(e=>e.textContent==='URL')"));
  await evaluate("[...document.querySelectorAll('.library-add-menu [role=menuitem]')].find(e=>e.textContent==='URL').click()");
  await wait("document.querySelector('.fixture-mark').textContent.includes('仅收到审阅意图：url')");
  assert.equal(await evaluate("[...document.querySelectorAll('.shared-library-inspector dt')].some(e=>e.textContent==='URL')"),false);
  await evaluate("(()=>{const row=document.querySelectorAll('.lit-row')[1];row.focus();row.click()})()");await wait("!document.querySelector('.library-add-menu')");
  assert.equal(await evaluate("document.querySelectorAll('.library-count').length"),1);
  assert.equal(await evaluate("document.activeElement===document.querySelector('.lit-row.selected')"),true);
  // Exercising actual pointer hover catches the shared button-hover cascade:
  // selection must remain legible and its composite SVG must follow the theme.
  const hoverPoint=await evaluate("(()=>{const r=document.querySelector('.lit-row.selected').getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()");
  await call('Input.dispatchMouseEvent',{type:'mouseMoved',...hoverPoint});
  for(const theme of ['light','dark']){
    await evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)}`);
    const colours=await evaluate("(()=>{const row=document.querySelector('.lit-row.selected:hover');const style=getComputedStyle(row);return [style.color,style.backgroundColor,getComputedStyle(row.querySelector('img')).filter]})()");
    const luminance=css=>css.match(/\d+/g).slice(0,3).map(Number).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((a,v,i)=>a+v*[.2126,.7152,.0722][i],0);
    const [a,b]=colours.slice(0,2).map(luminance).sort((x,y)=>y-x);
    assert.ok((a+.05)/(b+.05)>=4.5,`selected hover has poor contrast: ${theme} ${colours}`);
    assert.equal(colours[2],theme==='dark'?'invert(1)':'none');
  }
  await evaluate("delete document.documentElement.dataset.theme");await capture('literature.png');
  await call('Page.navigate',{url:base+'/library.html'});await wait("document.readyState==='complete' && document.title==='Litshop'");
  assert.equal(await evaluate("document.querySelector('#workspace').childElementCount"),0);
  // Static fixture has no backend API; this deliberately checks that actual
  // browser default fetch sends an HTTP request and gets a non-success HTTP
  // classification, not Chromium's Illegal invocation before network.
  // The gallery previously selected its narrow (480px) fixture. Measure the desktop rail at the desktop viewport.
  await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
  await call('Page.navigate',{url:base+'/browser.html'});await wait("!!document.querySelector('.browser-nav-item')");
  const rail=await evaluate("({header:document.querySelector('.browser-header').getBoundingClientRect().height,rail:document.querySelector('.browser-nav').getBoundingClientRect().width,button:document.querySelector('.browser-nav-item').getBoundingClientRect().width,height:document.querySelector('.browser-nav-item').getBoundingClientRect().height,glyph:document.querySelector('.browser-nav-item img').getBoundingClientRect().width,caption:document.querySelector('.browser-nav-item').textContent})");
  assert.deepEqual(rail,{header:34,rail:64,button:56,height:52,glyph:20,caption:''});
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.browser-app-menu .menu-trigger')].map(b=>b.textContent)"),['文件','编辑','视图','工具','帮助']);
  await evaluate("document.querySelector('.browser-app-menu .menu-trigger').click()");assert.ok(await evaluate("[...document.querySelectorAll('.browser-app-menu .popup button')].every(b=>b.disabled)"));
  // Stable toolbar trigger, native focus and keyboard dismissal.
  await evaluate("(()=>{const t=document.querySelectorAll('.browser-app-menu .menu-trigger')[3];window.checkedMenu=t;t.focus();t.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));})()");
  assert.equal(await evaluate("document.activeElement?.closest('.browser-app-menu .popup')!==null"),true);
  await evaluate("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))");
  assert.equal(await evaluate("document.activeElement===window.checkedMenu && !document.querySelector('.browser-app-menu .popup')"),true);
  await evaluate("window.checkedMenu.click();[...document.querySelectorAll('.browser-app-menu .popup button')].find(b=>b.textContent==='Agent 配置').click()");
  await wait("!!document.querySelector('.browser-settings-dialog[open]')");
  await evaluate("document.querySelector('.browser-settings-close').click()");
  await wait("!document.querySelector('.browser-settings-dialog')");
  assert.equal(await evaluate("document.activeElement===window.checkedMenu"),true);
  const transportCategory=await evaluate("(async()=>{const {BrowserReadHost,previewErrorCategory}=await import('./browser-host.js');try{await new BrowserReadHost().capabilities();return 'unexpected-success'}catch(e){return previewErrorCategory(e)}})()");
  assert.equal(transportCategory,'http-unavailable');assert.ok(network.includes(base+'/api/preview/capabilities'));
  // Real production browser page currently runs against a static-only local
  // server. The actual failed HTTP request (not a synthetic inbox row) must
  // enter the single native-style footer and retain its initiating source.
  await wait("document.querySelector('.browser-notification').dataset.severity==='error'");
  await evaluate("document.querySelector('.browser-notification').click()");await wait("document.querySelector('.browser-notification-row')");
  const initial=await evaluate("({message:document.querySelector('.browser-notification-message').textContent,source:document.querySelector('.browser-notification-meta span').textContent,count:document.querySelector('.browser-notification-title').textContent,transient:!document.querySelector('.browser-status').hidden,w:document.querySelector('.browser-notification-history').offsetWidth,h:document.querySelector('.browser-notification-history').offsetHeight})");
  assert.deepEqual(initial,{message:'预览服务无法完成此请求。',source:'文献库',count:'通知 (1)',transient:false,w:420,h:196});
  // Hold exact row-removal keyboard focus while the next actual HTTP
  // failure arrives. The old entry moves down one position, but Enter must
  // still remove that same row, never the newly arrived error.
  const originalFocus=await evaluate("(()=>{const b=document.querySelector('[data-notification-action=remove]');b.focus();return b.dataset.notificationRow})()");
  await evaluate("document.querySelector('.browser-nav-item[aria-label=研究]').click()");
  await wait("document.querySelectorAll('.browser-notification-row').length===2");
  assert.equal(await evaluate("document.querySelector('.browser-notification-meta span').textContent"),'研究');
  assert.equal(await evaluate("document.querySelector('.browser-status').hidden"),true);
  await capture('notification-inbox.png');
  assert.equal(await evaluate("document.activeElement?.dataset.notificationRow"),originalFocus);
  const enter=async()=>{await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key:'Enter',code:'Enter',windowsVirtualKeyCode:13,nativeVirtualKeyCode:13});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Enter',code:'Enter',windowsVirtualKeyCode:13,nativeVirtualKeyCode:13})};
  await enter();await wait("document.querySelectorAll('.browser-notification-row').length===1");
  const remaining=await evaluate("({id:document.querySelector('[data-notification-action=remove]').dataset.notificationRow,active:document.activeElement?.dataset.notificationRow,source:document.querySelector('.browser-notification-meta span').textContent})");
  assert.notEqual(remaining.id,originalFocus);assert.equal(remaining.active,remaining.id);assert.equal(remaining.source,'研究');
  // An outside focused control stays focused across the next incoming
  // failure (programmatic activation does not dispatch an outside pointer).
  await evaluate("(()=>{document.querySelector('.browser-sidebar-splitter').focus();document.querySelector('.browser-nav-item[aria-label=文献]').click()})()");
  await wait("document.querySelectorAll('.browser-notification-row').length===2");
  assert.equal(await evaluate("document.activeElement===document.querySelector('.browser-sidebar-splitter')"),true);
  await evaluate("(()=>{const b=document.querySelector('.browser-notification-action[aria-pressed]');b.focus();b.click()})()");
  assert.equal(await evaluate("document.querySelector('.browser-notification-action[aria-pressed]').getAttribute('aria-pressed')"),'true');
  assert.equal(await evaluate("document.activeElement?.dataset.notificationAction"),'mute');
  await evaluate("document.querySelector('[aria-label=关闭通知记录]').click()");
  await evaluate("document.querySelector('.browser-nav-item[aria-label=文献]').click()");await wait("document.querySelector('.browser-notification').dataset.severity==='error'");
  assert.equal(await evaluate("document.querySelector('.browser-status').hidden"),true);
  await evaluate("document.querySelector('.browser-notification').click()");await wait("document.querySelectorAll('.browser-notification-row').length===3");
  await evaluate("document.querySelector('[aria-label=移除此条通知]').click()");assert.equal(await evaluate("document.querySelectorAll('.browser-notification-row').length"),2);
  await evaluate("document.querySelector('[data-notification-action=clear]').focus()");await enter();await wait("document.querySelector('.browser-notification-title').textContent==='通知 (0)'");assert.equal(await evaluate("document.activeElement?.dataset.notificationAction"),'close');
  assert.equal(await evaluate("document.querySelector('.browser-notification').dataset.severity"),'normal');await capture('notification-cleared.png');
  await call('Emulation.setDeviceMetricsOverride',{width:360,height:660,deviceScaleFactor:1,mobile:false});await delay(100);
  const popup=await evaluate("(()=>{const r=document.querySelector('.browser-notification-history').getBoundingClientRect();return {left:r.left,right:r.right,width:document.documentElement.clientWidth}})()");
  assert(popup.left>=0&&popup.right<=popup.width,JSON.stringify(popup));await capture('notification-narrow.png');
  await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27,nativeVirtualKeyCode:27});await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27,nativeVirtualKeyCode:27});
  await wait("!document.querySelector('.browser-notification-history')");assert.equal(await evaluate("document.activeElement===document.querySelector('.browser-notification')"),true);


  assert.ok(!errors.length,errors.join('\n'));console.log(JSON.stringify({desktop:bounds,overlay,narrow,productionEmpty:true,evidence},null,2));
}finally{try{ws?.close()}catch{};browser?.kill();server.kill();await delay(500);if(evidence!==temporary)await rm(temporary,{recursive:true,force:true})}
