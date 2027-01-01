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
 assert.equal(formatTokens(1000000),'1.00M');assert.equal(formatTokens(1000000000),'1.00B');assert.equal(formatTokens(34120),'34.12k');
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
test('read-only progress never forwards unapproved prompt, result, path or nested raw fields',()=>{
 const privateText='SYNTHETIC_PRIVATE_NOT_IN_PROGRESS';
 const turn={attemptId:'a',turn:2,startedMs:100,endedMs:150,outcome:'completed',tokenBasis:'provider_turn',observedModelCalls:1,elapsedMs:50,
   stats:{read:100,readCache:0,write:10,averageTps:20},providerTools:{started:1,completed:1,failed:0,denied:0,unresolved:0}};
 const work={coverage:'partial',measuredMs:20,observedIntervals:1,clockEpochs:1,agentTimeUnknown:true};
 const task={id:'task',title:'Task',status:'claimed',todoCounts:{done:0,total:1},times:{createdMs:1},effectiveWork:work,latestTurn:turn,actualAgent:{name:'Reviewer',role:'reviewer'}};
 const attempt={id:'a',status:'completed',times:{startedMs:100,endedMs:150},latestTurn:turn};
 const todo={id:'todo',title:'Invalidated',status:'invalidated',invalidatedMs:200,reason:'Explicit authorized TODO invalidation reason'};
 const progress={selection:'project',projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[task],attempts:[attempt]};
 const snapshot={...base.snapshot,taskId:'p',todos:[todo],progress};
 const readonly={...base,snapshot};
 assert.deepEqual(decodeHostMessage(readonly),readonly);
 const artifact={projectId:'p',receiptId:'5d0bd3e9-657b-4ae9-aa17-1e5a161042d3',file:{workspaceId:'opaque-workspace',generation:1,relativePath:'private/report.md',sha256:'a'.repeat(64)},kind:'source',actions:[]};
 const summary={title:'Raw report',overview:privateText,committedAtMs:1};
 const mutations=[
   {taskPrompt:privateText},{summary},{output:privateText},{absolutePath:'/synthetic/private/file'},
   {artifacts:[artifact]},{artifactCapabilities:{source:['open']}},{stats:{balance:{amount:1,currency:'USD'}}},
   {progress:{...progress,rawEvent:{prompt:privateText}}},
   {progress:{...progress,tasks:[{...task,output:privateText}]}},
   {progress:{...progress,tasks:[{...task,todoCounts:{...task.todoCounts,raw:privateText}}]}},
   {progress:{...progress,tasks:[{...task,actualAgent:{...task.actualAgent,programPath:'/synthetic/private/program'}}]}},
   {progress:{...progress,tasks:[{...task,effectiveWork:{...work,raw:privateText}}]}},
   {progress:{...progress,tasks:[{...task,latestTurn:{...turn,stats:{...turn.stats,raw:privateText}}}]}},
   {progress:{...progress,tasks:[{...task,latestTurn:{...turn,providerTools:{...turn.providerTools,raw:privateText}}}]}},
   {progress:{...progress,attempts:[{...attempt,output:privateText}]}},
   {todos:[{...todo,sourcePath:'/synthetic/private/todo'}]},
 ];
 for(const mutation of mutations) assert.equal(decodeHostMessage({...readonly,snapshot:{...snapshot,...mutation}}),undefined,
   'read-only boundary accepted '+Object.keys(mutation).join(','));
 // Actual separately authorized conversation payloads retain their existing
 // prompt/summary/artifact contract; the redacted progress rule is not a
 // generic blanket prohibition on those features.
 assert.ok(decodeHostMessage({...base,snapshot:{...base.snapshot,taskPrompt:privateText,summary,artifacts:[artifact]}}));
});
test('artifact controls require exact committed receipt and host capability; stale or forged intent never matches',async()=>{
 const {isArtifactRef,visibleArtifactActions,matchArtifactIntent}=await import('../dist/contracts.js');
 const artifact={projectId:'p',receiptId:'5d0bd3e9-657b-4ae9-aa17-1e5a161042d3',file:{workspaceId:'opaque-workspace',generation:2,relativePath:'src/results.svg',sha256:'a'.repeat(64)},kind:'svg',documentHandle:'opaque-handle-0001',actions:['open','preview']};
 const snapshot={...base.snapshot,artifacts:[artifact],artifactCapabilities:{svg:['open']}};
 const envelope={version:1,type:'research.intent',projectId:'p',taskId:'t',expectedRevision:1,requestId:'webview-1',command:{kind:'open_artifact',artifact,mode:'open'}};
 assert.ok(isArtifactRef(artifact));
 assert.deepEqual(visibleArtifactActions(snapshot,artifact),['open']);
 assert.deepEqual(matchArtifactIntent(snapshot,envelope),{artifact,mode:'open'});
 assert.deepEqual(visibleArtifactActions({...snapshot,artifactCapabilities:undefined},artifact),[]);
 assert.equal(matchArtifactIntent({...snapshot,artifactCapabilities:undefined},envelope),undefined);
 for(const patch of [{projectId:'wrong'},{taskId:'wrong'},{expectedRevision:0},{command:{...envelope.command,mode:'preview'}},{command:{...envelope.command,kind:'open_file'}}])assert.equal(matchArtifactIntent(snapshot,{...envelope,...patch}),undefined);
 for(const forged of [{...artifact,projectId:'wrong'},{...artifact,receiptId:'1d0bd3e9-657b-4ae9-aa17-1e5a161042d3'},{...artifact,documentHandle:'opaque-handle-9999'},{...artifact,file:{...artifact.file,relativePath:'different.svg'}},{...artifact,file:{...artifact.file,generation:3}},{...artifact,file:{...artifact.file,workspaceId:'other'}},{...artifact,file:{...artifact.file,sha256:'b'.repeat(64)}}])assert.equal(matchArtifactIntent(snapshot,{...envelope,command:{...envelope.command,artifact:forged}}),undefined);
 for(const invalid of [{...artifact,receiptId:'model-supplied'},{...artifact,documentHandle:undefined},{...artifact,documentHandle:'file:///tmp/a'},{...artifact,documentHandle:'https://example.com/a'},{...artifact,file:{...artifact.file,relativePath:'C:/private'}},{...artifact,file:{...artifact.file,absolutePath:'/tmp/a'}},{...artifact,file:{...artifact.file,sha256:undefined}},{...artifact,actions:['open','open']}])assert.equal(isArtifactRef(invalid),false);
 assert.ok(decodeHostMessage({...base,snapshot}));
 assert.equal(decodeHostMessage({...base,snapshot:{...snapshot,artifacts:[artifact,{...artifact,file:{...artifact.file,sha256:'b'.repeat(64)}}]}}),undefined);
 assert.equal(decodeHostMessage({...base,snapshot:{...snapshot,artifacts:[{...artifact,projectId:'other'}]}}),undefined);
 const metadata={...artifact,documentHandle:undefined,actions:[]};assert.ok(isArtifactRef(metadata));assert.deepEqual(visibleArtifactActions(snapshot,metadata),[]);
 const html={...artifact,kind:'html'};assert.deepEqual(visibleArtifactActions(snapshot,html),[]);
});
