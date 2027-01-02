import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {BrowserReadHost,parsePreviewSelection,refreshedStylesheet} from '../dist/browser-host.js';
import {formatBalance,toolbarStatistics,progressLabels} from '../dist/contracts.js';
const id='321e1794-9eeb-4f19-b41a-1aa1ac00c498';
const taskId='321e1794-9eeb-4f19-b41a-1aa1ac00c499';
const summary={id,title:'Actual typed record',revision:'18446744073709551615'};
const project={id,name:'Actual project',generation:'3'};
const rpcSnapshot={projectId:id,taskId:id,revision:8,taskTitle:'Actual project',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:'Actual project',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Task',status:'pending',todoCounts:{done:0,total:0}}]}};
const wrap=s=>({version:1,type:'research.snapshot',snapshot:s});
const libraryMessage={version:1,type:'library.snapshot',snapshot:{viewRevision:1,locale:'zh-CN',mode:'detail',items:[],selectedItemId:id,detail:{summary,creators:[],attachments:0,notes:0,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false}};
test('real browser adapter uses fixed same-origin read transport and exact issued identities',async()=>{
 const requests=[];
 const replies={'capabilities':{version:1,readOnly:true,library:true,researchProgress:true},'library':{items:[summary],hasMore:false},'library/select':libraryMessage,'research':{projects:[project],hasMore:false},'research/select':wrap(rpcSnapshot),'research/task':wrap({...rpcSnapshot,taskId,progress:{...rpcSnapshot.progress,selection:'task',canSelectTask:false}}),'clear':{ok:true}};
 const host=new BrowserReadHost(async(url,options)=>{requests.push({url,options});assert.match(url,/^\/api\/preview\//);assert.equal(options.headers['X-Litshop-Preview'],'1');assert.equal(options.credentials,'omit');assert.equal(options.redirect,'error');return Response.json(replies[url.slice('/api/preview/'.length)])});
 assert.deepEqual(await host.capabilities(),replies.capabilities);assert.deepEqual(await host.library(),replies.library);
 assert.deepEqual(await host.selectItem(summary),libraryMessage);assert.deepEqual(await host.projects(),replies.research);
 const scoped=await host.selectProject(project);assert.equal((await host.selectTask(project,scoped,taskId)).taskId,taskId);
 await host.clear('research');assert.deepEqual(JSON.parse(requests.find(r=>r.url.endsWith('/library/select')).options.body),{itemId:id,revision:summary.revision});
 assert.deepEqual(JSON.parse(requests.find(r=>r.url.endsWith('/research/task')).options.body),{projectId:id,taskId,revision:8});
 await assert.rejects(()=>host.selectTask(project,scoped,'321e1794-9eeb-4f19-b41a-1aa1ac00c497'));
});
test('backend failures remain errors, never synthetic or writable fallback',async()=>{
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json({},{status:503})).library());
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json({...libraryMessage,snapshot:{...libraryMessage.snapshot,canReviewMetadata:true}})).selectItem(summary));
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json(wrap({...rpcSnapshot,canSend:true}))).selectProject(project));
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json({version:1,readOnly:false,library:true,researchProgress:true})).capabilities());
 const source=await readFile(new URL('../dist/browser.js',import.meta.url),'utf8');const html=await readFile(new URL('../dist/browser.html',import.meta.url),'utf8');assert.ok(!source.includes('preview.js')&&!source.includes('library-preview')&&!html.includes('合成测试数据'));
});
test('toolbar labels use actual cumulative counters and current TPS; no guessed money',()=>{
 assert.equal(toolbarStatistics({rounds:8,toolCalls:12,currentTps:42.12}),'轮次 8 · 工具 12 · 速度 42.12 TPS');
 assert.equal(toolbarStatistics({rounds:8,toolCalls:12,currentTps:42.12},'en-US'),'Turns 8 · Tools 12 · Speed 42.12 TPS');
 assert.equal(toolbarStatistics({averageTps:42.12}),'');
 assert.equal(formatBalance(12.34,'CNY'),'￥12.34');assert.equal(formatBalance(12.3,'USD'),'$12.30');assert.equal(formatBalance(12,'CRD'),undefined);
});
test('default browser fetch retains its native global receiver',async()=>{
 const original=globalThis.fetch;let actualCall=false;
 globalThis.fetch=function(url,options){assert.equal(this,globalThis);assert.equal(url,'/api/preview/capabilities');assert.equal(options.headers['X-Litshop-Preview'],'1');actualCall=true;return Promise.resolve(Response.json({version:1,readOnly:true,library:true,researchProgress:false}))};
 try{assert.equal((await new BrowserReadHost().capabilities()).researchProgress,false);assert.equal(actualCall,true)}finally{globalThis.fetch=original}
});

test('progress terminology preserves elapsed vs work and uses the requested heading',()=>{
 assert.deepEqual([progressLabels().table,progressLabels().elapsed,progressLabels().work],['进度表','历时','工作时间']);
 assert.deepEqual([progressLabels('en-US').table,progressLabels('en-US').elapsed,progressLabels('en-US').work],['Progress table','Elapsed','Work time']);
});

test('hot reload retains only opaque selection identities and fixed revision-qualified styles',async()=>{
 assert.deepEqual(parsePreviewSelection({mode:'library',itemId:id}),{mode:'library',itemId:id});
 assert.deepEqual(parsePreviewSelection({mode:'research',projectId:id,taskId}),{mode:'research',projectId:id,taskId});assert.deepEqual(parsePreviewSelection({mode:'research',projectId:id,coordinatorId:taskId}),{mode:'research',projectId:id,coordinatorId:taskId});assert.equal(parsePreviewSelection({mode:'research',projectId:id,taskId,coordinatorId:taskId}),undefined);assert.equal(parsePreviewSelection({mode:'research',projectId:id,coordinatorId:id}),undefined);
 for(const raw of [{mode:'research',taskId},{mode:'library',itemId:'C:/private'},{mode:'library',itemId:id,metadata:{title:'private'}},{mode:'research',projectId:id,workspace:'/host/path'},{mode:'research',projectId:id,generation:'2'}])assert.equal(parsePreviewSelection(raw),undefined);
 const rev='a'.repeat(64),base='http://127.0.0.1:4174/browser.html';
 assert.equal(refreshedStylesheet('gallery.css',base,rev),'http://127.0.0.1:4174/gallery.css?v='+rev);
 assert.equal(refreshedStylesheet('research.css?v='+'b'.repeat(64),base,rev),'http://127.0.0.1:4174/research.css?v='+rev);
 for(const href of ['https://other.example/gallery.css','../else/gallery.css','file:///tmp/gallery.css','index.js','gallery.css?external=1','gallery.css#x'])assert.equal(refreshedStylesheet(href,base,rev),undefined);
 assert.equal(refreshedStylesheet('gallery.css',base,'bad'),undefined);
 const host=new BrowserReadHost(async(url,options)=>{assert.equal(url,'/api/preview/assets-version');assert.equal(options.headers['X-Litshop-Preview'],'1');assert.equal(options.cache,'no-store');return Response.json({version:1,cssRevision:rev,jsRevision:'b'.repeat(64)})});
 assert.deepEqual(await host.assetsVersion(),{version:1,cssRevision:rev,jsRevision:'b'.repeat(64)});
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json({version:1,cssRevision:'bad',jsRevision:rev})).assetsVersion());
});

test('sidebar typography is independently scoped to proportional UI text, not research content',async()=>{
 const css=await readFile(new URL('../dist/browser.css',import.meta.url),'utf8');
 assert.match(css,/\.browser-sidebar\{font-family:"Segoe UI","Microsoft YaHei UI",system-ui,"PingFang SC","Noto Sans CJK SC",sans-serif;font-weight:400;letter-spacing:normal\}/);
 assert.match(css,/\.browser-sidebar \.browser-row-title\{font-family:inherit;font-weight:400;font-size:14px;letter-spacing:normal\}/);
 assert.ok(!/\.browser-content\{[^}]*font-family:/.test(css));
});

test('sealed result root requires actual capability, uses opaque continuation, accepts sparse pages and denies hidden fields',async()=>{
 const token='10000000-0000-4000-8000-000000000002',ticket='10000000-0000-4000-8000-000000000003',rid='10000000-0000-4000-8000-000000000001';
 const cap={version:1,readOnly:true,library:true,researchProgress:false,sealedResearchResultList:true};
 const sparse={items:[],examined:12,unverified:1,hasMore:true,nextToken:token};
 let calls=[];
 const host=new BrowserReadHost(async(url,options)=>{calls.push(url);if(url.endsWith('/capabilities'))return Response.json(cap);if(url.endsWith('/results'))return Response.json(sparse);assert.deepEqual(JSON.parse(options.body),{token});return Response.json({items:[{id:rid,title:'Actual sealed',revision:'2'}],examined:2,unverified:0,hasMore:false});});
 assert((await host.capabilities()).sealedResearchResultList);assert.deepEqual(await host.sealedResults(),sparse);
 assert.deepEqual((await host.sealedResults(token)).items,[{id:rid,title:'Actual sealed',revision:'2'}]);
 assert.equal(calls.length,3);
 const old=new BrowserReadHost(async()=>Response.json({...cap,sealedResearchResultList:undefined}));await old.capabilities();await assert.rejects(old.sealedResults());
 for(const bad of [{...sparse,path:'/private'}, {...sparse,examined:13}, {...sparse,unverified:13},{...sparse,hasMore:false},{...sparse,nextToken:'not-token'},{...sparse,items:[{id:rid,title:'Lookalike',revision:'1'}]},{...sparse,items:[{id:rid,title:'Seal',revision:'2',rawProof:'secret'}]}]){
  const h=new BrowserReadHost(async(url)=>Response.json(url.endsWith('/capabilities')?cap:bad));await h.capabilities();await assert.rejects(h.sealedResults());
 }
 const replay=new BrowserReadHost(async(url)=>Response.json(url.endsWith('/capabilities')?cap:{...sparse,nextToken:ticket}));await replay.capabilities();await assert.rejects(replay.sealedResults(ticket));
 assert.deepEqual(parsePreviewSelection({mode:'library',sealedResults:true,itemId:rid}),{mode:'library',sealedResults:true,itemId:rid});
 assert.equal(parsePreviewSelection({mode:'library',sealedResults:true,cursor:token}),undefined);
});

test('ordinary library uses exact opaque continuation and keeps each page bounded',async()=>{
 const token='10000000-0000-4000-8000-000000000002';
 const row=i=>({id:'20000000-0000-4000-8000-'+String(i).padStart(12,'0'),title:'Fixture '+i,revision:'1'});
 const first={items:Array.from({length:64},(_,i)=>row(i+1)),hasMore:true,nextToken:token},second={items:[row(65)],hasMore:false};
 const requests=[];
 const host=new BrowserReadHost(async(url,options)=>{requests.push([url,options.body]);return Response.json(url.endsWith('/page')?second:first)});
 assert.deepEqual(await host.library(),first);assert.deepEqual(await host.library(undefined,token),second);
 assert.deepEqual(requests,[['/api/preview/library',undefined],['/api/preview/library/page',JSON.stringify({token})]]);
 for(const invalid of [{...first,nextToken:undefined},{...first,nextToken:'raw key'},{...first,items:[row(1)]},{...first,items:[...first.items,row(65)]},{...first,hasMore:false},{...first,cursor:{title:'private',id:row(64).id}}]){
  await assert.rejects(()=>new BrowserReadHost(async()=>Response.json(invalid)).library());
 }
 await assert.rejects(()=>new BrowserReadHost(async()=>Response.json(first)).library(undefined,token));
 await assert.rejects(()=>host.library(undefined,'untrusted'));
});

test('ordinary metadata search is explicitly advertised; continuation retains exact query without sending a raw cursor',async()=>{
 const query='Fixture literature',token='10000000-0000-4000-8000-000000000004';
 const items=Array.from({length:64},(_,i)=>({...summary,id:'21000000-0000-4000-8000-'+String(i+1).padStart(12,'0')}));
 const requests=[];
 const host=new BrowserReadHost(async(url,options)=>{requests.push([url,options.body]);if(url.endsWith('/capabilities'))return Response.json({version:1,readOnly:true,library:true,libraryMetadataSearch:true,researchProgress:false});if(url.endsWith('/search'))return Response.json({items,hasMore:true,nextToken:token,query});return Response.json({items:[],hasMore:false,query})});
 await assert.rejects(()=>host.library(undefined,undefined,query));
 assert.equal((await host.capabilities()).libraryMetadataSearch,true);
 assert.deepEqual(await host.library(undefined,undefined,query),{items,hasMore:true,nextToken:token,query});
 assert.deepEqual(await host.library(undefined,token,query),{items:[],hasMore:false,query});
 assert.deepEqual(requests.slice(1),[['/api/preview/library/search',JSON.stringify({query})],['/api/preview/library/page',JSON.stringify({token})]]);
 await assert.rejects(()=>host.library(undefined,token,'different query'));
 for(const q of ['','  ',' trimmed ','\0','中'.repeat(1366)])await assert.rejects(()=>host.library(undefined,undefined,q));
});

test('full reload reissues only the current opaque page anchor, with fresh selection rows and query',async()=>{
 const anchor='10000000-0000-4000-8000-000000000010',fresh='10000000-0000-4000-8000-000000000011';
 const caps={version:1,readOnly:true,library:true,libraryMetadataSearch:true,libraryPageRestore:true,researchProgress:false};
 const page={items:[summary],hasMore:false,query:'Actual typed',restoreToken:fresh};
 assert.deepEqual(parsePreviewSelection({mode:'library',itemId:id,restoreToken:anchor}),{mode:'library',itemId:id,restoreToken:anchor});
 for(const raw of [{mode:'library',restoreToken:anchor,query:'private'},{mode:'library',restoreToken:anchor,cursor:anchor},{mode:'library',restoreToken:anchor,sealedResults:true},{mode:'library',restoreToken:'not-opaque'}])assert.equal(parsePreviewSelection(raw),undefined);
 const host=new BrowserReadHost(async(url,options)=>{if(url.endsWith('/capabilities'))return Response.json(caps);assert.equal(url,'/api/preview/library/restore');assert.deepEqual(JSON.parse(options.body),{token:anchor});return Response.json(page)});
 await assert.rejects(()=>host.restoreLibrary(anchor));await host.capabilities();assert.deepEqual(await host.restoreLibrary(anchor),page);
 for(const response of [{...page,restoreToken:anchor},{...page,restoreToken:undefined},{...page,query:' padded '},{...page,query:'中'.repeat(1366)},{...page,path:'/private'}]){
  const bad=new BrowserReadHost(async(url)=>Response.json(url.endsWith('/capabilities')?caps:response));await bad.capabilities();await assert.rejects(()=>bad.restoreLibrary(anchor));
 }
});
