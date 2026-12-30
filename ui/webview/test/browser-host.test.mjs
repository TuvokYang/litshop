import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {BrowserReadHost} from '../dist/browser-host.js';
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
