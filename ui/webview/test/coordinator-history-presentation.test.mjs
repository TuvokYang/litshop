import {test} from 'node:test';import assert from 'node:assert/strict';import {decodeCoordinatorHistory} from '../dist/coordinator-history-presentation.js';
const projectId='12000000-0000-4000-8000-000000000001',conversationId='12000000-0000-4000-8000-000000000002',scope={projectId,conversationId,generation:'6',viewRevision:24,mainRevision:'24'};
test('retain actual complete two-party text and optional recorded stats, reject fake terminal or raw metadata',()=>{
 const turn={index:0,startedMs:100,endedMs:120,outcome:'completed',profileName:'实际代理',userText:'实际问题',assistantText:'实际回答',metrics:{observedModelCalls:1,read:0},model:'actual-model'};
 const actual={...scope,availability:'available',totalTurns:1,turns:[turn],hasMore:false};assert.deepEqual(decodeCoordinatorHistory(actual),actual);
 for(const t of [{...turn,assistantText:undefined},{...turn,outcome:undefined},{...turn,index:2},{...turn,rawPrompt:'private'},{...turn,metrics:{observedModelCalls:1,rawKey:'private'}},{...turn,metrics:undefined}])assert.equal(decodeCoordinatorHistory({...actual,turns:[t]}),undefined);
 assert(decodeCoordinatorHistory({...scope,availability:'missing',totalTurns:0,turns:[],hasMore:false}));assert.equal(decodeCoordinatorHistory({...actual,availability:'missing'}),undefined);
 const pending={index:0,startedMs:100,profileName:'实际代理',userText:'已记录请求'};assert(decodeCoordinatorHistory({...actual,turns:[pending]}));
});
test('child terminal archive is separate; no unfinished assistant or Coordinator-shaped alias',async()=>{
 const {decodeTaskHistory}=await import('../dist/coordinator-history-presentation.js');const taskId='12000000-0000-4000-8000-000000000003',attemptId='12000000-0000-4000-8000-000000000004';
 const task={projectId,generation:'6',viewRevision:24,taskId,attemptId,claimRevision:'20',availability:'available',totalTurns:1,turns:[{index:0,startedMs:100,endedMs:120,outcome:'completed',profileName:'actual',userText:'Validate method',assistantText:'actual reply'}],hasMore:false};
 assert.deepEqual(decodeTaskHistory(task),task);
 for(const invalid of [{...task,attemptId:projectId},{...task,totalTurns:0,turns:[]},{...task,turns:[{...task.turns[0],endedMs:undefined,outcome:undefined,assistantText:undefined}]},{...task,conversationId},{...task,claimRevision:'25'}])assert.equal(decodeTaskHistory(invalid),undefined);
});
