import test from 'node:test';import assert from 'node:assert/strict';import {create} from '@bufbuild/protobuf';
import {NativeGraphViewSchema,ReviewNativeGraphActionSchema,NativeGraphControlResultSchema,NativeGraphProposalState as State,NativeResearchTarget,ResearchRole} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {validateGraphView,graphRequest,validateGraphReview,validateGraphOutcome} from '../src/native_graph_model';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),scope={ownerSession:id(1),projectId:id(2),projectGeneration:3n,target:NativeResearchTarget.MAIN},A=id(3),B=id(4),P=id(5),hash='a'.repeat(64);
const labels=[{taskId:A,title:'Research source',taskRevision:4n,role:ResearchRole.RESEARCHER},{taskId:B,title:'Target',taskRevision:5n,role:ResearchRole.EXECUTOR}];
const proposal={proposalId:P,sequence:7n,revision:7n,projectGeneration:3n,baseRevision:0n,draftDigest:hash,coordinatorConversationId:id(6),coordinatorEpoch:id(7),sourceTurn:2n,edits:[{kind:1,taskId:A},{kind:1,taskId:B}],pins:[{taskId:B,expectedTaskRevision:5n}],state:State.PENDING,createdMs:1n,updatedMs:1n};
test('typed graph proposals require exact reviewed payload, exact pin set and durable completion',()=>{
 const view=create(NativeGraphViewSchema,{scope,viewId:id(8),latestRevision:0n,schedulerAvailable:true,taskLabels:labels,proposals:[proposal]});validateGraphView(view,3n,0n,16);
 assert.throws(()=>validateGraphView({...view,taskLabels:[view.taskLabels[0]]},3n,0n,16));assert.throws(()=>validateGraphView({...view,proposals:[{...view.proposals[0],edits:[{...view.proposals[0].edits[0],rolePromptOverride:'hidden mutation'}]}]},3n,0n,16));
 const request=graphRequest(view,{case:'proposalDecision',value:{proposalId:P,expectedProposalRevision:7n,apply:true}});
 const review=create(ReviewNativeGraphActionSchema,{request,preview:{case:'proposal',value:{proposal,taskLabels:labels,reviewedDigest:hash}}});validateGraphReview(view,request,review);
 const result=create(NativeGraphControlResultSchema,{outcome:{case:'proposal',value:{proposalId:P,state:State.APPLIED,graphRevision:1n,graphDigest:hash,pinnedTaskIds:[B],journalOutcomeRecorded:true}}});validateGraphOutcome(request,review,result);
 assert(result.outcome.case==='proposal');const receipt=result.outcome.value;
 assert.throws(()=>validateGraphOutcome(request,review,{...result,outcome:{case:'proposal',value:{...receipt,pinnedTaskIds:[]}}}));
 assert.throws(()=>validateGraphOutcome(request,review,{...result,outcome:{case:'proposal',value:{...receipt,journalOutcomeRecorded:false}}}));
 const partial=create(NativeGraphControlResultSchema,{outcome:{case:'proposal',value:{proposalId:P,state:State.COMMITTED_AWAITING_PINS,graphRevision:1n,graphDigest:hash,pinnedTaskIds:[],journalOutcomeRecorded:false}}});validateGraphOutcome(request,review,partial);
});
test('explicit graph pin review carries actual task identity and digest, replay cannot rebind arbitrary task revision',()=>{
 const view=create(NativeGraphViewSchema,{scope,viewId:id(8),latestRevision:1n,schedulerAvailable:true,taskLabels:labels,graph:{revision:1n,projectGeneration:3n,digest:hash,tasks:labels.map(t=>({taskId:t.taskId,title:t.title,taskRevision:t.taskRevision,role:t.role,pending:true}))}});validateGraphView(view,3n,0n,0,1n);
 assert.throws(()=>graphRequest(view,{case:'pinTasks',value:{graphRevision:1n,items:[{taskId:B,expectedTaskRevision:3n}]}}));
 const old=structuredClone(view);old.graph!.requiresRoleRebind=true;assert.throws(()=>graphRequest(old,{case:'pinTasks',value:{graphRevision:1n,items:[{taskId:B,expectedTaskRevision:5n}]}}));const unresolved=structuredClone(view);unresolved.taskLabels[1].title=undefined;assert.throws(()=>graphRequest(unresolved,{case:'pinTasks',value:{graphRevision:1n,items:[{taskId:B,expectedTaskRevision:5n}]}}));
 const request=graphRequest(view,{case:'pinTasks',value:{graphRevision:1n,items:[{taskId:B,expectedTaskRevision:5n}]}});
 const seal={taskId:B,expectedTaskRevision:5n,graphRevision:1n,graphDigest:hash,taskConfigDigest:'b'.repeat(64),title:'Target',role:ResearchRole.EXECUTOR};
 const review=create(ReviewNativeGraphActionSchema,{request,preview:{case:'pins',value:{items:[seal]}}});validateGraphReview(view,request,review);
 const result=create(NativeGraphControlResultSchema,{outcome:{case:'pins',value:{items:[{taskId:B,taskRevision:8n,graphRevision:1n,graphDigest:hash,taskConfigDigest:seal.taskConfigDigest,changed:true}]}}});validateGraphOutcome(request,review,result);
 assert(result.outcome.case==='pins');const receipt=result.outcome.value;assert.throws(()=>validateGraphOutcome(request,review,{...result,outcome:{case:'pins',value:{...receipt,items:[{...receipt.items[0],taskConfigDigest:hash}]}}}));
});
