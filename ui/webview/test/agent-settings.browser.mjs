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
const profiles=Array.from({length:24},(_,i)=>({id:'p-'+i,revision:1,name:i?'测试配置 '+i:'ACP 科研配置',enabled:true,roles:['coordinator','executor','verifier','reviewer','writer','translator','assistant','researcher'],provider:'codex',model:'gpt-5',thinking:'high',capabilities:['ACP','Native'],transport:'both',contextBudget:128000,toolCount:6,connection:{kind:'managed',timeoutSeconds:90,workingDirectory:'temporary',environmentRefCount:2,persistentAuth:true,requireOsIsolation:true,osIsolationAvailable:false},prompt:{template:'evidence',customConfigured:true},network:{mode:'direct',source:'profile'},policies:{edit:'reviewer'}}));
// Isolated typed fixture: model sources are intentionally mixed to prove
// source labels and ACP override; no actual provider/model invocation.
profiles[0].modelOverview={model:'gpt-5',contextWindow:200000,contextSource:'acp',maxInputTokens:180000,maxInputSource:'catalog_reference',maxOutputTokens:32000,maxOutputSource:'catalog_reference',source:'acp_with_catalog_reference',capabilities:{image_input:true,image_output:false,audio_input:true,pdf_input:true,tool_calling:true,reasoning:true,prompt_cache:true,web_search:false,asr:true},capabilitySource:'catalog_reference',acpPromptCapabilities:{text:true,image:false,audio:true,embeddedContext:false},priceInfo:[]};
profiles[1].modelOverview={model:'gpt-5',source:'catalog_reference',contextWindow:128000,contextSource:'catalog_reference',capabilities:{image_input:true,audio_input:false,web_fetch:true,parallel_tool_calling:true,embedding:true,rerank:true},capabilitySource:'catalog_reference',priceInfo:[]};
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
 const wholeRows='(()=>{const l=document.querySelector(".agent-settings-list"),b=l.getBoundingClientRect(),rows=[...l.querySelectorAll(".agent-profile-row:not([open]):not([hidden]),.agent-settings-add")],painted=rows.filter(r=>getComputedStyle(r).opacity!=="0");return painted.length>0&&painted.every(r=>{const x=r.getBoundingClientRect();return x.top>=b.top-.5&&x.bottom<=b.top+l.clientHeight+.5})})()';
 const barGeometry=async()=>evaluate('(()=>{const l=document.querySelector(".agent-settings-list"),b=l.getBoundingClientRect(),a=l.querySelector(".agent-settings-add"),r=a.getBoundingClientRect(),i=a.firstElementChild.getBoundingClientRect(),prev=[...l.querySelectorAll(".agent-profile-row:not([hidden])")].at(-1).getBoundingClientRect();return {direct:a.parentElement===l,fill:Math.abs(r.width-l.clientWidth)<.5&&Math.abs(r.left-b.left)<.5,center:Math.abs(i.left+i.width/2-r.left-r.width/2)<.5&&Math.abs(i.top+i.height/2-r.top-r.height/2)<.5,after:Math.abs(r.top-prev.bottom-4)<.5,left:document.elementFromPoint(r.left+5,r.top+r.height/2)?.closest(".agent-settings-add")===a,right:document.elementFromPoint(r.right-5,r.top+r.height/2)?.closest(".agent-settings-add")===a,transparent:getComputedStyle(a).backgroundColor==="rgba(0, 0, 0, 0)",noBorder:getComputedStyle(a).borderTopWidth==="0px"}})()');
 const expectedBar={direct:true,fill:true,center:true,after:true,left:true,right:true,transparent:true,noBorder:true};
 const alignment=async()=>evaluate('(()=>{const d=document.querySelector(".agent-settings-detail").getBoundingClientRect(),n=document.querySelector(".agent-settings-nav button").getBoundingClientRect(),s=document.querySelector(".agent-settings-search").getBoundingClientRect(),l=document.querySelector(".agent-settings-list").getBoundingClientRect(),row=document.querySelector(".agent-profile-row:not([hidden])"),head=row.querySelector("summary").getBoundingClientRect(),range=el=>{const r=document.createRange();r.selectNodeContents(el);const b=r.getBoundingClientRect();return {x:b.x,y:b.y,w:b.width,h:b.height}},name=range(row.querySelector(".agent-profile-name")),role=range(row.querySelector(".agent-role-tag")),subtitle=range(row.querySelector(".agent-profile-subtitle")),cap=range(row.querySelector(".agent-cap-tag")),icon=document.querySelector(".agent-settings-search img").getBoundingClientRect();return {controls:Math.abs(n.top-s.top)<.5&&Math.abs(n.height-s.height)<.5,padding:Math.abs(s.top-d.top-(d.bottom-l.bottom))<.5,lines:name.x===role.x&&role.x===subtitle.x&&name.y<role.y&&role.y<subtitle.y,border:getComputedStyle(row).borderBottomWidth,fonts:{name:getComputedStyle(row.querySelector(".agent-profile-name")).fontFamily,role:getComputedStyle(row.querySelector(".agent-role-tag")).fontFamily,subtitle:getComputedStyle(row.querySelector(".agent-profile-subtitle")).fontFamily},bounds:{name,role,subtitle,cap,head:{y:head.y,h:head.height},icon:{x:icon.x,y:icon.y,w:icon.width,h:icon.height},search:{x:s.x,y:s.y,w:s.width,h:s.height},nav:{x:n.x,y:n.y,w:n.width,h:n.height}}}})()');
 assert.equal(await evaluate('document.querySelector(".agent-settings-search").querySelectorAll("button").length'),0);
 await wait(wholeRows);
 const condensed=await evaluate('[...document.querySelectorAll(".agent-profile-row")].slice(0,3).map(row=>[...row.querySelectorAll(".agent-model-badge-group")].map(g=>({source:g.getAttribute("aria-label"),text:g.textContent})))');
 assert.ok(condensed[0].some(g=>g.source==='ACP 报告'&&g.text.includes('音频'))&&condensed[0].some(g=>g.source==='目录参考'&&g.text.includes('推理'))&&!condensed[0].some(g=>g.text.includes('图像')||g.text.includes('PDF')||g.text.includes('搜索')));
 assert.ok(condensed[1].some(g=>g.source==='目录参考'&&g.text.includes('图像')&&g.text.includes('网页获取'))&&!condensed[1].some(g=>g.source==='ACP 报告'));
 assert.equal(condensed[2].length,0);
 let a=await alignment();assert.ok(a.controls&&a.padding&&a.lines&&a.border==='0px',JSON.stringify(a));
 const collapsedBackground=await evaluate('getComputedStyle(document.querySelector(".agent-profile-row")).backgroundColor');
 assert.notEqual(collapsedBackground,'rgba(0, 0, 0, 0)');
 assert.ok(await evaluate('(()=>{const i=document.querySelector(".agent-settings-add img");return i.complete&&i.naturalWidth>0&&i.src.endsWith("/icons/model-add.svg")})()'));
 await writeFile(path.join(evidence,'alignment-730.json'),JSON.stringify(a,null,2));
 assert.ok(await evaluate('document.querySelector(".agent-settings-add").getBoundingClientRect().top>document.querySelector(".agent-settings-list").getBoundingClientRect().bottom'));
 const dimensions=await evaluate('(()=>{const list=document.querySelector(".agent-settings-list"),add=list.querySelector(".agent-settings-add"),before=add.getBoundingClientRect().top;list.scrollTop=400;return {overflow:list.scrollHeight>list.clientHeight,before,after:add.getBoundingClientRect().top}})()');
 assert.ok(dimensions.overflow&&dimensions.before>dimensions.after,JSON.stringify(dimensions));
 await wait(wholeRows);await capture('scrolled.png');
 await evaluate('document.querySelector(".agent-settings-list").scrollTop=0');await wait(wholeRows);await capture('profiles.png');
 await call('Emulation.setDeviceMetricsOverride',{width:1280,height:1080,deviceScaleFactor:1,mobile:false});await wait(wholeRows);await pause(100);
 a=await alignment();assert.ok(a.controls&&a.padding&&a.lines&&a.border==='0px',JSON.stringify(a));await writeFile(path.join(evidence,'alignment-1080.json'),JSON.stringify(a,null,2));
 await capture('profiles-1080.png');
 await evaluate('(()=>{const l=document.querySelector(".agent-settings-list");l.scrollTop=l.scrollHeight})()');
 await wait('document.querySelector(".agent-settings-add").getBoundingClientRect().bottom<=document.querySelector(".agent-settings-list").getBoundingClientRect().bottom+.5&&getComputedStyle(document.querySelector(".agent-settings-add")).opacity!=="0"');
 await wait(wholeRows);
 assert.ok(await evaluate('(()=>{const l=document.querySelector(".agent-settings-list"),first=[...l.querySelectorAll(".agent-profile-row")].find(r=>getComputedStyle(r).opacity!=="0");return !!first&&Math.abs(first.getBoundingClientRect().top-l.getBoundingClientRect().top)<1})()'));
 await capture('last-row-1080.png');assert.deepEqual(await barGeometry(),expectedBar);
 await call('Emulation.setDeviceMetricsOverride',{width:730,height:620,deviceScaleFactor:1,mobile:false});
 await evaluate('(()=>{const s=document.querySelector("input[type=search]");s.focus();s.value="ACP 科研";s.dispatchEvent(new Event("input",{bubbles:true}))})()');
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row:not([hidden])").length'),1);
 assert.equal(await evaluate('document.activeElement===document.querySelector("input[type=search]")'),true);
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").style.getPropertyValue("--agent-list-tail")'),"0.00px");
 await wait(wholeRows);assert.deepEqual(await barGeometry(),expectedBar);await capture('short-list.png');
 const hoverEdges=await evaluate('(()=>{const r=document.querySelector(".agent-settings-add").getBoundingClientRect();return [{x:r.left+8,y:r.top+r.height/2},{x:r.right-8,y:r.top+r.height/2}]})()');
 for(const [i,edge] of hoverEdges.entries()){
   await call('Input.dispatchMouseEvent',{type:'mouseMoved',...edge});
   await wait('document.querySelector(".agent-settings-add").matches(":hover")&&getComputedStyle(document.querySelector(".agent-settings-add")).backgroundColor!=="rgba(0, 0, 0, 0)"');
   await capture(i?'short-list-add-hover-right.png':'short-list-add-hover-left.png');
 }
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:5,y:300});

 await evaluate('document.querySelector(".agent-profile-row summary").click()');
 await wait('!!document.querySelector(".agent-profile-row[open]")');
 assert.equal(await evaluate('getComputedStyle(document.querySelector(".agent-profile-row[open]")).backgroundColor'),collapsedBackground);
 assert.equal(await evaluate('getComputedStyle(document.querySelector(".agent-profile-row[open]")).borderTopWidth'),'0px');
 assert.equal(await evaluate('getComputedStyle(document.querySelector(".agent-profile-row[open] .agent-profile-details")).backgroundColor'),'rgba(0, 0, 0, 0)');
 assert.deepEqual(await evaluate('[...document.querySelectorAll(".agent-profile-row[open] [role=tab]")].map(b=>b.textContent)'),['连接','能力','工具','提示','高级','网络','日志']);
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=capabilities]").click()');
 const model=await evaluate('document.querySelector(".agent-profile-row[open] [role=tabpanel]").textContent');
 for(const text of ['宿主预算（估算）','200.00k tokens','ACP 报告','180.00k tokens','32.00k tokens','目录参考','模型能力','ACP 输入通道','语音识别'])assert.ok(model.includes(text),text);
 assert.ok(!model.includes('价格参考')&&!model.includes('最大输入 200.00k'));
 assert.ok(model.includes('提供方档位：此处仅显示参考/报告容量')&&model.includes('只有 ACP 实际报告支持的可编辑档位'));
 await capture('model-capabilities.png');
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=prompt]").click()');
 assert.ok(await evaluate('document.querySelector(".agent-profile-row[open] [role=tabpanel]").textContent.includes("证据")'));
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=network]").click()');
 assert.ok(await evaluate('document.querySelector(".agent-profile-row[open] [role=tabpanel]").textContent.includes("直连")'));
 await evaluate('document.querySelector(".agent-profile-row[open] [data-tab=connection]").click()');
 const roles=await evaluate('[...document.querySelectorAll(".agent-profile-row[open] .agent-settings-role-grid label")].map(l=>{const c=l.querySelector("input").getBoundingClientRect(),text=[...l.childNodes].find(n=>n.nodeType===3),r=document.createRange();r.selectNode(text);const b=r.getBoundingClientRect();return {name:l.textContent,check:{x:c.x,y:c.y,w:c.width,h:c.height},text:{x:b.x,y:b.y,w:b.width,h:b.height}}})');
 assert.ok(roles.length===8&&roles.every(c=>Math.abs(c.check.y+c.check.h/2-c.text.y-c.text.h/2)<=2&&Math.abs(c.check.x+c.check.w+6-c.text.x)<1),JSON.stringify(roles));
 await writeFile(path.join(evidence,'role-alignment.json'),JSON.stringify(roles,null,2));await capture('expanded.png');
 await evaluate('document.querySelector(".agent-profile-row[open] [aria-label=研究器]").click()');
 await wait('window.testIntents.some(m=>m.type==="agent.settings.review")');
 const intent=await evaluate('window.testIntents.find(m=>m.type==="agent.settings.review")');
 assert.equal(intent.viewId,'owner-view-1');assert.deepEqual(intent.command,{kind:'set_role',profileId:'p-0',profileRevision:1,role:'researcher',enabled:false});
 assert.equal(await evaluate('document.querySelector(".agent-profile-row[open] [aria-label=研究器]").checked'),true); // pending not optimistic
 const fresh=structuredClone(snapshot);fresh.viewId='owner-view-2';fresh.revision=2;fresh.profiles[0].revision=2;fresh.profiles[0].roles=fresh.profiles[0].roles.filter(r=>r!=='researcher');
 await push(fresh);await wait('document.querySelector(".agent-profile-row[open] [aria-label=研究器]")?.checked===false');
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
 await evaluate('(()=>{const l=document.querySelector(".agent-settings-list");l.scrollTop=l.scrollHeight})()');
 await wait('document.querySelector(".agent-settings-add").getBoundingClientRect().bottom<=document.querySelector(".agent-settings-list").getBoundingClientRect().bottom+.5&&getComputedStyle(document.querySelector(".agent-settings-add")).opacity!=="0"');
 assert.deepEqual(await barGeometry(),expectedBar);await capture('narrow-last.png');
 const edge=await evaluate('(()=>{const r=document.querySelector(".agent-settings-add").getBoundingClientRect();return {x:r.right-8,y:r.top+r.height/2}})()');
 // Real pointer click far from the plus icon proves the entire strip is the
 // one owner-reviewed button, rather than a small nested target.
 await call('Input.dispatchMouseEvent',{type:'mousePressed',...edge,button:'left',clickCount:1});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',...edge,button:'left',clickCount:1});
 await wait('window.testIntents.some(m=>m.command?.kind==="add_profile")');
 // Same entry point without native bridge: no owner data or command can appear.
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'delete window.acquireVsCodeApi;'});
 await call('Page.navigate',{url:base+'/settings-test.html'});await wait('!!document.querySelector(".agent-settings-nav")');
 await evaluate('window.postMessage('+JSON.stringify({version:1,type:'agent.settings.snapshot',snapshot})+',"*")');
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row").length'),0);
 assert.equal(await evaluate('!!document.querySelector(".agent-settings-add")'),false);
 // Exercise the exact existing component with a controlled, inert native
 // read projection and no command host. This is real DOM rendering, not
 // a Windows physical owner transport acceptance.
 const inert=structuredClone(snapshot);inert.viewId='read-only-view';inert.revision=3;
 inert.profiles=inert.profiles.slice(0,1);inert.capabilities=Object.fromEntries(Object.keys(caps).map(k=>[k,false]));
 inert.ownerRules=[{level:'global',savedRevision:'1',rules:['Actual saved fixture rule']}];
 inert.mcpPresets=[{name:'Saved fixture MCP',kind:'outbound',state:'saved'},{name:'Saved fixture MCP',kind:'outbound',state:'saved'}];
 await call('Emulation.setDeviceMetricsOverride',{width:730,height:620,deviceScaleFactor:1,mobile:false});
 assert.equal(await evaluate(`(async()=>{const {AgentSettingsView}=await import('./agent-settings-view.js');
  const root=document.createElement('main');root.id='read-only-settings';document.body.replaceChildren(root);
  const view=new AgentSettingsView(root,undefined,true);window.readOnlySettings=view;
  return view.update(${JSON.stringify(inert)});
 })()`),true);
 await evaluate('document.querySelector(".agent-profile-row summary").click()');
 assert.equal(await evaluate('document.querySelectorAll(".agent-profile-row").length'),1);
 assert.equal(await evaluate('[...document.querySelectorAll(".agent-settings-role-grid input")].every(c=>c.disabled)&&!document.querySelector(".agent-settings-add,.agent-settings-actions")'),true);
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="Rules").click()');
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent.includes("Actual saved fixture rule")'),true);
 await evaluate('[...document.querySelectorAll(".agent-settings-nav button")].find(b=>b.textContent==="MCP").click()');
 assert.equal(await evaluate('document.querySelectorAll(".agent-settings-list .agent-resource-row").length'),2);
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent.includes("已保存（外部）")&&!document.querySelector(".agent-settings-list input,.agent-settings-list button")'),true);
 const emptyMcp={...inert,viewId:'mcp-empty',revision:4,mcpPresets:[]};
 assert.equal(await evaluate('window.readOnlySettings.update('+JSON.stringify(emptyMcp)+')'),true);
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent'),'未配置');
 const absentMcp={...inert,viewId:'mcp-absent',revision:5,mcpPresets:undefined};
 assert.equal(await evaluate('window.readOnlySettings.update('+JSON.stringify(absentMcp)+')'),true);
 assert.equal(await evaluate('document.querySelector(".agent-settings-list").textContent'),'不可用');
 assert.equal(await evaluate('window.readOnlySettings.update('+JSON.stringify(snapshot)+')'),false,'no command host means no native action flags');
 await evaluate('window.readOnlySettings.dispose()');
 assert.equal(await evaluate('document.querySelector("#read-only-settings").children.length'),0);
 // Explicit native handoff view demands an actual trusted click. The
 // controlled host records the intent only; it cannot perform a mutation.
 const staged={...snapshot,viewId:'actual-click-review',revision:4,profiles:inert.profiles};
 assert.equal(await evaluate(`(async()=>{const {AgentSettingsView}=await import('./agent-settings-view.js');
  const root=document.querySelector('#read-only-settings');window.nativeGestureIntents=[];
  const view=new AgentSettingsView(root,{send:m=>window.nativeGestureIntents.push(m)},true,true);window.nativeGestureView=view;
  return view.update(${JSON.stringify(staged)});
 })()`),true);
 await evaluate('document.querySelector(".agent-settings-add").click()');
 assert.equal(await evaluate('window.nativeGestureIntents.length'),0,'synthetic DOM click cannot issue native owner form request');
 const actualGesture=await evaluate('(()=>{const r=document.querySelector(".agent-settings-add").getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()');
 await call('Input.dispatchMouseEvent',{type:'mousePressed',...actualGesture,button:'left',clickCount:1});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',...actualGesture,button:'left',clickCount:1});
 await wait('window.nativeGestureIntents.length===1');
 assert.equal(await evaluate('window.nativeGestureIntents[0].command.kind'),'add_profile');
 await evaluate('window.nativeGestureView.dispose()');
 // The production native conversation entry point renders the same approved
 // researcher glyph from a typed isolated host snapshot. No actual provider
 // or permission is fabricated by the component.
 await call('Page.addScriptToEvaluateOnNewDocument',{source:'window.researchIntents=[];window.acquireVsCodeApi=()=>({postMessage:m=>window.researchIntents.push(m)});'});
 await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/index.html'});await wait('window.researchIntents?.some(m=>m.type==="research.ready")');
 const projectId='10000000-0000-4000-8000-000000000001',taskId='10000000-0000-4000-8000-000000000002';
 const researcher={projectId,taskId,revision:1,locale:'zh-CN',taskTitle:'研究器文献核验',role:'researcher',status:'running',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
   progress:{selection:'task',projectTitle:'科研验证',taskCounts:{done:0,total:2},todoCounts:{done:0,total:0},transcriptAvailable:false,actualAgent:{name:'Researcher A',role:'researcher'}}};
 await evaluate('window.postMessage('+JSON.stringify({version:1,type:'research.snapshot',snapshot:researcher})+',"*")');
 await wait('(()=>{const glyph=[...document.querySelectorAll(".task-title img")].find(i=>i.src.endsWith("/agent-researcher.svg"));return !!glyph&&glyph.complete&&glyph.naturalWidth>0&&glyph.title==="研究器"})()');
 await capture('researcher-task.png');

 assert.equal(errors.length,0,JSON.stringify(errors));
 assert.ok(requests.every(url=>url.startsWith(base)||url==='about:blank'),JSON.stringify(requests));
 console.log('Agent settings Chromium acceptance passed: eight profile roles/researcher glyph/full-width add/model provenance/unknown hidden/layout/search/scroll/roles/typed owner intent/resources/narrow/empty unauthenticated');
}finally{ws?.close();if(browser&&!chromeExited){browser.kill();await Promise.race([new Promise(r=>browser.once('exit',r)),pause(1000)])}server.close();await rm(temporary,{recursive:true,force:true})}
