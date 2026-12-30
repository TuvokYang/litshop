import test from 'node:test';
import assert from 'node:assert/strict';
import {decodeHostMessage,isWorkspaceRelativePath,isWorkspaceFileRef,formatTokens} from '../dist/contracts.js';
import {readFile} from 'node:fs/promises';
test('workspace paths are portable relative IDs only',()=>{
  for(const p of ['notes/论文.md','results/method check.csv','src/main.rs'])assert.equal(isWorkspaceRelativePath(p),true,p);
  for(const p of ['/tmp/p','C:\\Users\\x','C:foo','//server/share','\\\\server\\share','file:///home/u','a/../b','a//b','a/%2e%2e/b','Ｃ：/x','a/NUL','a/LPT1','a/trailing.','a/.litshop-workspace'])assert.equal(isWorkspaceRelativePath(p),false,p);
  assert.equal(isWorkspaceFileRef({workspaceId:'opaque-workspace',generation:1,relativePath:'a/b'}),true);
  assert.equal(isWorkspaceFileRef({workspaceId:'opaque-workspace',generation:1,relativePath:'a/b',absolutePath:'/host/path'}),false);
  assert.equal(isWorkspaceFileRef({workspaceId:'C:',generation:1,relativePath:'a/b'}),false);
});
const base={version:1,type:'research.snapshot',snapshot:{projectId:'p',taskId:'t',revision:1,taskTitle:'title',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]}};
test('malformed and unauthorized structure rejected at presentation boundary',()=>{
 assert.ok(decodeHostMessage(base));assert.equal(decodeHostMessage({...base,version:2}),undefined);
 assert.equal(decodeHostMessage({...base,snapshot:{...base.snapshot,attachments:[{workspaceId:'w',generation:1,relativePath:'C:/absolute'}]}}),undefined);
 assert.equal(decodeHostMessage({...base,snapshot:{...base.snapshot,revision:-1}}),undefined);
 assert.equal(decodeHostMessage({...base,snapshot:{...base.snapshot,stats:{read:-2}}}),undefined);
 assert.equal(decodeHostMessage({...base,snapshot:{...base.snapshot,policy:{mode:'grant_all',rows:[],allowedModes:[]}}}),undefined);
 assert.ok(decodeHostMessage({version:1,type:'research.clear'}));
});
test('production source imports no synthetic fixture and preview is labeled',async()=>{
 const production=await readFile(new URL('../dist/index.js',import.meta.url),'utf8');
 const html=await readFile(new URL('../dist/index.html',import.meta.url),'utf8');const preview=await readFile(new URL('../dist/preview.html',import.meta.url),'utf8');
 assert.ok(!production.includes('fixture-project')&&!production.includes('preview.js')&&!html.includes('preview.js'));
 assert.ok(preview.includes('合成测试数据')&&preview.includes('preview.js'));
 assert.equal(formatTokens(1000000),'1.00M');assert.equal(formatTokens(34120),'34.12K');
});
test('read-only project and task projections preserve real status and measurements',()=>{
 const turn={attemptId:'a',turn:2,startedMs:100,endedMs:150,outcome:'interrupted',tokenBasis:'observed_model_calls',observedModelCalls:2,elapsedMs:50,stats:{read:200,readCache:0},providerTools:{started:2,completed:1,failed:1,denied:0,unresolved:0}};
 const work={coverage:'partial',measuredMs:20,observedIntervals:1,clockEpochs:1,agentTimeUnknown:true};
 const common={projectTitle:'Research',taskCounts:{done:4,total:7},todoCounts:{done:6,total:300},hasMoreTodos:true,transcriptAvailable:false};
 const read={...base,snapshot:{...base.snapshot,status:'interrupted',todos:[{id:'todo',title:'invalidated',status:'invalidated',invalidatedMs:200,effectiveWork:work}],progress:{...common,selection:'task',latestTurn:turn,effectiveWork:work,attempts:[{id:'a',status:'interrupted',times:{startedMs:100,endedMs:150},latestTurn:turn}]}}};
 assert.deepEqual(decodeHostMessage(read),read);
 const project={...base,snapshot:{...base.snapshot,taskId:'p',progress:{...common,selection:'project',tasks:[{id:'parent',title:'Parent',status:'claimed',todoCounts:{done:0,total:1}},{id:'child',parentId:'parent',title:'Child',status:'invalidated',todoCounts:{done:1,total:1}}],canSelectTask:true}}};
 assert.deepEqual(decodeHostMessage(project),project);
 for(const fake of [{canSend:true},{canStop:true},{canAttach:true},{messages:[{id:'m',kind:'assistant',text:'fake'}]},{agents:{choices:[]}},{queueModes:['next_turn']},{policy:{mode:'manual',allowedModes:['manual'],rows:[]}}])assert.equal(decodeHostMessage({...read,snapshot:{...read.snapshot,...fake}}),undefined);
 assert.equal(decodeHostMessage({...project,snapshot:{...project.snapshot,progress:{...project.snapshot.progress,todoCounts:{done:301,total:300}}}}),undefined);
 assert.equal(decodeHostMessage({...read,snapshot:{...read.snapshot,progress:{...read.snapshot.progress,effectiveWork:{...work,coverage:'unknown'}}}}),undefined);
});
