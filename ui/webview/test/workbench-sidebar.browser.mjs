// Isolated actual browser DOM/geometry and pointer check against a closed
// synthetic read backend. The application source and icons are real; this
// fixture is not a native host, workbench database or production mutation.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp,readFile,writeFile,mkdir,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {fileURLToPath} from 'node:url';
const dist=fileURLToPath(new URL('../dist/',import.meta.url)),profile=await mkdtemp(path.join(tmpdir(),'litshop-sidebar-tree-'));
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const uid=n=>'11111111-1111-4111-8111-'+String(n).padStart(12,'0');
const project={id:uid(1),name:'真实层级测试项目',generation:'3'};
const second={id:uid(2),name:'未展开项目',generation:'1'};
const tasks=[
 {id:uid(11),title:'研究规划',status:'running',todoCounts:{done:0,total:1},actualAgent:{name:'Researcher',role:'researcher'}},
 {id:uid(12),parentId:uid(11),title:'实验执行',status:'pending',todoCounts:{done:0,total:1},actualAgent:{name:'Executor',role:'executor'}},
 {id:uid(13),parentId:uid(12),title:'核验子任务',status:'pending',todoCounts:{done:0,total:1},actualAgent:{name:'Verifier',role:'verifier'}},
 {id:uid(14),title:'独立写作',status:'completed',todoCounts:{done:1,total:1},actualAgent:{name:'Writer',role:'writer'}},
];
const chat={id:uid(20),title:'已有独立对话',revision:'1',messageCount:0,workspaceReady:false};
const caps={version:1,readOnly:true,library:true,researchProgress:true,sealedResearchResultList:true,independentChatRead:true};
let projectRevision=8;
const snapshot=(p,task)=>({version:1,type:'research.snapshot',snapshot:{
 projectId:p.id,taskId:task?.id??p.id,revision:projectRevision,taskTitle:task?.title??p.name,status:task?.status??'pending',todos:[],messages:[],
 canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:task?'task':'project',
 projectTitle:p.name,projectGeneration:p.generation,taskCounts:{done:1,total:4},todoCounts:{done:task?.todoCounts.done??1,total:task?.todoCounts.total??4},
 transcriptAvailable:false,...(task?{actualAgent:task.actualAgent}:{canSelectTask:true,tasks})}}});
const calls=[],errors=[];
const mime={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml','.woff2':'font/woff2','.woff':'font/woff'};
const server=createServer(async(req,res)=>{
 try{
  const url=new URL(req.url,'http://127.0.0.1'),name=url.pathname.slice(1);
  if(name.startsWith('api/preview/')){
   const route=name.slice('api/preview/'.length),chunks=[];for await(const chunk of req)chunks.push(chunk);
   const body=chunks.length?JSON.parse(Buffer.concat(chunks).toString()):undefined;calls.push({route,method:req.method,body});
   const get=()=>assert.equal(req.method,'GET'),post=()=>assert.equal(req.method,'POST');let value;
   if(route==='capabilities'){get();value=caps;}
   else if(route==='library'){get();value={items:[],hasMore:false};}
   else if(route==='library/results'){get();value={items:[],examined:0,unverified:0,hasMore:false};}
   else if(route==='research'){get();value={projects:[project,second],hasMore:false};}
   else if(route==='chats'){get();value={chats:[chat],hasMore:false};}
   else if(route==='clear'){post();assert(['research','library'].includes(body.view));value={ok:true};}
   else if(route==='research/select'){post();assert.deepEqual(body,{projectId:project.id,generation:'3'});value=snapshot(project);}
   else if(route==='research/events'){post();assert.deepEqual(body,{projectId:project.id,generation:'3',revision:projectRevision,afterSequence:'0'});value={projectId:project.id,generation:'3',revision:projectRevision,afterSequence:'0',highWaterSequence:'0',discardedThrough:'0',historyGap:false,events:[]};}
   else if(route==='research/task'){post();assert.equal(body.projectId,project.id);const task=tasks.find(t=>t.id===body.taskId);assert(task);value=snapshot(project,task);}
   else if(route==='assets-version'){get();value={version:1,cssRevision:'a'.repeat(64),jsRevision:'a'.repeat(64)};}
   else throw Error('Unexpected read route '+route);
   return res.writeHead(200,{'Content-Type':'application/json','Cache-Control':'no-store'}).end(JSON.stringify(value));
  }
  if(!/^(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_.-]+$/.test(name)||name.includes('..')||!mime[path.extname(name)])return res.writeHead(404).end();
  try{const data=await readFile(path.join(dist,name));return res.writeHead(200,{'Content-Type':mime[path.extname(name)]}).end(data)}catch{return res.writeHead(404).end()}
 }catch(error){errors.push(String(error));res.writeHead(400).end();}
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const base='http://127.0.0.1:'+server.address().port;
let browser,ws,seq=0;
try{
 browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-gpu','--disable-dev-shm-usage','--disable-background-networking','--disable-extensions','--no-first-run','--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'],{stdio:'ignore'});
 let debug;for(let i=0;i<120;i++){try{debug=Number((await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split('\n')[0]);if(debug)break}catch{}await pause(50)}
 assert(debug,'Actual Chromium CDP unavailable');
 const pages=await(await fetch('http://127.0.0.1:'+debug+'/json/list')).json();
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl);
 await new Promise((resolve,reject)=>{ws.addEventListener('open',resolve,{once:true});ws.addEventListener('error',reject,{once:true})});
 const pending=new Map();ws.addEventListener('message',event=>{const m=JSON.parse(event.data);if(m.id){const p=pending.get(m.id);pending.delete(m.id);m.error?p?.reject(Error(m.error.message)):p?.resolve(m.result);}else if(m.method==='Runtime.exceptionThrown')errors.push(m.params.exceptionDetails);});
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,{resolve,reject});ws.send(JSON.stringify({id,method,params}))});
 const evaluate=async expression=>{const r=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(JSON.stringify(r.exceptionDetails));return r.result.value};
 const wait=async expr=>{for(let i=0;i<100;i++){if(await evaluate(expr))return;await pause(30)}throw Error('Timeout '+expr)};
 const click=async expression=>{const pos=await evaluate('(()=>{const e='+expression+';if(!e||e.disabled)return null;const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()');assert(pos,expression);
  await call('Input.dispatchMouseEvent',{type:'mousePressed',...pos,button:'left',clickCount:1});
  await call('Input.dispatchMouseEvent',{type:'mouseReleased',...pos,button:'left',clickCount:1});};
 const capture=async(name)=>{if(!process.env.EVIDENCE_DIR)return;await mkdir(process.env.EVIDENCE_DIR,{recursive:true});const image=await call('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});await writeFile(path.join(process.env.EVIDENCE_DIR,name),Buffer.from(image.data,'base64'));};
 const readCount=()=>calls.filter(c=>c.route!=='assets-version').length;
 const section=label=>'document.querySelector(".browser-tree-section-toggle[aria-label='+label+']")';
 const task=title=>'document.querySelector(".browser-tree-row.task[aria-label='+title+']")';
 await call('Page.enable');await call('Runtime.enable');await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
 await call('Page.navigate',{url:base+'/browser.html'});await wait('!!document.querySelector(".browser-all-library.selected")');
 assert.equal(await evaluate('document.querySelectorAll(".browser-all-library.selected").length'),1);
 assert.equal(await evaluate('document.querySelector(".browser-all-library img").getAttribute("src").endsWith("/library.svg")'),true);
 const beforeLibrary=readCount();await click(section('文献'));assert.equal(await evaluate('document.querySelector("#browser-sidebar-library").hidden'),true);
 await click(section('文献'));assert.equal(await evaluate('document.querySelector("#browser-sidebar-library").hidden'),false);assert.equal(readCount(),beforeLibrary);
 await click('document.querySelector(".browser-results-root")');await wait('!!document.querySelector(".browser-results-root.selected")');
 assert.equal(await evaluate('document.querySelectorAll(".browser-all-library.selected").length'),1);
 await click('document.querySelector(".browser-nav-item[aria-label=研究]")');await wait('!!document.querySelector(".browser-project-row")&&!!document.querySelector("#browser-sidebar-chats")');
 await click('document.querySelector(".browser-project-row .browser-tree-row")');
 await wait('!!('+task('核验子任务')+')');
 const bounds=await evaluate(`(()=>{const p=${task('研究规划')},c=${task('实验执行')},g=${task('核验子任务')};
  const rows=[p,c,g].map(e=>({height:e.getBoundingClientRect().height,depth:Number(e.parentElement.dataset.treeDepth),
   icon:e.querySelector('img').getBoundingClientRect().x,guide:e.parentElement.querySelector('.browser-tree-guides').getBoundingClientRect().width,
   source:e.querySelector('img').getAttribute('src')}));
  return rows})()`);
 assert(bounds.every(r=>r.height<=24&&r.guide>0));assert.deepEqual(bounds.map(r=>r.depth),[1,2,3]);
 assert(bounds[1].icon-bounds[0].icon>=10&&bounds[2].icon-bounds[1].icon>=10);
 for(const [i,role] of ['researcher','executor','verifier'].entries())assert(bounds[i].source.endsWith('/agent-'+role+'.svg'));
 const pToggle='('+task('研究规划')+').parentElement.querySelector(".browser-tree-toggle")';
 const bToggle='('+task('实验执行')+').parentElement.querySelector(".browser-tree-toggle")';
 const beforeToggle=readCount();await click(bToggle);assert.equal(await evaluate('!!('+task('核验子任务')+')'),false);
 assert.equal(await evaluate('!!('+task('独立写作')+')'),true);await click(bToggle);assert(await evaluate('!!('+task('核验子任务')+')'));
 await click(pToggle);assert.equal(await evaluate('!!('+task('实验执行')+')'),false);assert(await evaluate('!!('+task('独立写作')+')'));
 await click(pToggle);assert(await evaluate('!!('+task('核验子任务')+')'));assert.equal(readCount(),beforeToggle);
 const hover=await evaluate('(()=>{const r=('+pToggle+').getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()');
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',...hover});
 const colors=await evaluate('(()=>{const b='+pToggle+',r=b.parentElement;return {row:getComputedStyle(r).backgroundColor,triangle:getComputedStyle(b).backgroundColor,width:r.getBoundingClientRect().width,body:r.parentElement.clientWidth}})()');
 assert(colors.row!=='rgba(0, 0, 0, 0)'&&colors.triangle==='rgba(0, 0, 0, 0)'&&Math.abs(colors.width-colors.body)<2,JSON.stringify(colors));
 await capture('sidebar-expanded.png');
 const heightSplit=()=>evaluate(`(()=>{const h=document.querySelector(".browser-tree-section-splitter"),r=h.getBoundingClientRect();
  const p=document.querySelector('.browser-tree-section[data-sidebar-section="research"]').getBoundingClientRect(),c=document.querySelector('.browser-tree-section[data-sidebar-section="chats"]').getBoundingClientRect();
  return {x:r.x+r.width/2,y:r.y+r.height/2,research:p.height,chats:c.height,hidden:h.hidden,now:Number(h.getAttribute("aria-valuenow")),min:Number(h.getAttribute("aria-valuemin")),max:Number(h.getAttribute("aria-valuemax"))}})()`);
 const first=await heightSplit();assert(!first.hidden&&first.research>72&&first.chats>72);
 await call('Input.dispatchMouseEvent',{type:'mousePressed',x:first.x,y:first.y,button:'left',clickCount:1});
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:first.x,y:first.y+60,button:'left',buttons:1});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',x:first.x,y:first.y+60,button:'left',clickCount:1});
 const moved=await heightSplit();assert(moved.research>first.research+45&&moved.chats<first.chats-45,JSON.stringify({first,moved}));
 assert(moved.now>first.now);assert.equal(readCount(),beforeToggle);
 const key=async(name,code)=>{await evaluate('document.querySelector(".browser-tree-section-splitter").focus()');await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key:name,code:name,windowsVirtualKeyCode:code});await call('Input.dispatchKeyEvent',{type:'keyUp',key:name,code:name,windowsVirtualKeyCode:code});};
 await key('ArrowUp',38);const keyboard=await heightSplit();assert(keyboard.research<moved.research-10);
 await key('Home',36);const min=await heightSplit();assert.equal(min.now,min.min);assert(min.research>=71);
 await key('End',35);const max=await heightSplit();assert.equal(max.now,max.max);assert(max.chats>=71);
 await key('ArrowUp',38);const touchStart=await heightSplit();
 await call('Emulation.setTouchEmulationEnabled',{enabled:true,maxTouchPoints:1});
 await call('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[{x:touchStart.x,y:touchStart.y,id:1}]});
 await call('Input.dispatchTouchEvent',{type:'touchMove',touchPoints:[{x:touchStart.x,y:touchStart.y-40,id:1}]});
 await call('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
 await call('Emulation.setTouchEmulationEnabled',{enabled:false});
 const retained=await heightSplit();assert(retained.research<touchStart.research-30,JSON.stringify({touchStart,retained}));
 await click(section('研究'));assert((await heightSplit()).hidden);assert.equal(await evaluate('document.querySelector("#browser-sidebar-research").hidden&&!document.querySelector("#browser-sidebar-chats").hidden'),true);
 await click(section('对话'));assert.equal(await evaluate('document.querySelector("#browser-sidebar-chats").hidden'),true);
 await click(section('研究'));assert.equal(await evaluate('!document.querySelector("#browser-sidebar-research").hidden&&document.querySelector("#browser-sidebar-chats").hidden'),true);
 await click(section('对话'));const reopened=await heightSplit();assert(!reopened.hidden&&Math.abs(reopened.research-retained.research)<2);assert.equal(readCount(),beforeToggle);await capture('sidebar-sections.png');
 await click(task('核验子任务'));await wait('('+task('核验子任务')+').classList.contains("selected")');
 assert(await evaluate('('+task('核验子任务')+').parentElement.classList.contains("selected")'));
 const splitter=await evaluate('(()=>{const r=document.querySelector(".browser-sidebar-splitter").getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+80,width:document.querySelector(".browser-sidebar").getBoundingClientRect().width}})()');
 await call('Input.dispatchMouseEvent',{type:'mousePressed',x:splitter.x,y:splitter.y,button:'left',clickCount:1});
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:splitter.x+36,y:splitter.y,button:'left',buttons:1});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',x:splitter.x+36,y:splitter.y,button:'left',clickCount:1});
 assert(await evaluate('document.querySelector(".browser-sidebar").getBoundingClientRect().width')>splitter.width+20);
 await call('Emulation.setDeviceMetricsOverride',{width:450,height:660,deviceScaleFactor:1,mobile:false});await pause(100);
 assert(await evaluate('[...document.querySelectorAll(".browser-tree-section-body")].every(e=>e.scrollWidth<=e.clientWidth+1)'));
 await capture('sidebar-narrow.png');
 const widthSplit=()=>evaluate(`(()=>{const h=document.querySelector('.browser-sidebar-splitter'),r=h.getBoundingClientRect();
 return {x:r.x+r.width/2,y:r.y+80,width:document.querySelector('.browser-sidebar').getBoundingClientRect().width,now:Number(h.getAttribute('aria-valuenow')),max:Number(h.getAttribute('aria-valuemax'))}})()`);
 const widthKey=async(name,code)=>{await evaluate('document.querySelector(".browser-sidebar-splitter").focus()');await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key:name,code:name,windowsVirtualKeyCode:code});await call('Input.dispatchKeyEvent',{type:'keyUp',key:name,code:name,windowsVirtualKeyCode:code});};
 const narrow=await widthSplit();assert(Math.abs(narrow.width-narrow.now)<2&&narrow.max<=157);
 await widthKey('Home',36);const narrowMin=await widthSplit();assert(narrowMin.width<narrow.width);
 await call('Input.dispatchMouseEvent',{type:'mousePressed',x:narrowMin.x,y:narrowMin.y,button:'left',clickCount:1});
 await call('Input.dispatchMouseEvent',{type:'mouseMoved',x:narrowMin.x+36,y:narrowMin.y,button:'left',buttons:1});
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',x:narrowMin.x+36,y:narrowMin.y,button:'left',clickCount:1});
 const narrowMoved=await widthSplit();assert(narrowMoved.width>narrowMin.width+30&&Math.abs(narrowMoved.width-narrowMoved.now)<2);
 await widthKey('Enter',13);assert.equal((await widthSplit()).now,0);await widthKey('Enter',13);assert(Math.abs((await widthSplit()).width-narrowMoved.width)<2);
 // Only now enable the actual browser event polling route. The preceding
 // branch-fold tests intentionally used a stable closed backend without it.
 caps.researchProgressEvents=true;
 await call('Emulation.setDeviceMetricsOverride',{width:1140,height:780,deviceScaleFactor:1,mobile:false});
 await click('document.querySelector(".browser-nav-item[aria-label=研究]")');await wait('!!document.querySelector(".browser-project-row")');
 await click('document.querySelector(".browser-project-row .browser-tree-row")');await wait('!!('+task('实验执行')+')');
 const pollCount=()=>calls.filter(c=>c.route==='research/events').length;
 const waitPoll=async(before)=>{for(let i=0;i<100&&pollCount()<=before;i++)await pause(50);assert(pollCount()>before,'Expected actual browser poll');};
 // A real changed title must replace the old projection yet restore only
 // the same project/generation/task focus; no task selection is emitted.
 await waitPoll(pollCount());await evaluate('('+task('实验执行')+').focus()');const priorPoll=pollCount();tasks[1].title='实验执行已更新';projectRevision++;
 await waitPoll(priorPoll);await wait('!!('+task('实验执行已更新')+')');assert(await evaluate('document.activeElement===('+task('实验执行已更新')+')'));
 const press=await evaluate('(()=>{const b='+task('实验执行已更新')+';window.__litshopPressedSidebar=b;const r=b.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()');
 await call('Input.dispatchMouseEvent',{type:'mousePressed',...press,button:'left',clickCount:1});
 await waitPoll(pollCount());assert(await evaluate('window.__litshopPressedSidebar===('+task('实验执行已更新')+')&&document.activeElement===window.__litshopPressedSidebar'));
 await call('Input.dispatchMouseEvent',{type:'mouseReleased',...press,button:'left',clickCount:1});await wait('('+task('实验执行已更新')+').classList.contains("selected")');
 assert.deepEqual(errors,[]);
 console.log('Actual Chromium left sidebar geometry and pointer: factual nested roles, guide lines, full row hover/selection, independent no-read section/branch folds, mouse/touch/keyboard vertical section sizing, original width drag, narrow clipping. Controlled backend only.');
}finally{ws?.close();browser?.kill();await new Promise(resolve=>server.close(resolve));await pause(150);await rm(profile,{recursive:true,force:true,maxRetries:3});}
