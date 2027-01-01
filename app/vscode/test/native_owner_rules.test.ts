import test from 'node:test';
import assert from 'node:assert/strict';
import {create} from '@bufbuild/protobuf';
import {NativeOwnerRuleLevel,NativeOwnerRuleScopeSchema,NativeOwnerRulesViewSchema,AgentSettingsProfilesSchema,NativeResearchScopeSchema,NativeResearchStatusSchema,NativeResearchTarget} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {projectNativeOwnerRules,mainTaskRulesWitness} from '../src/native_owner_rules_model';
import {NativeAgentSettingsBridge,type AgentSettingsPanelMessage} from '../src/agent_settings_bridge';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
test('saved owner Rules exact identity, bounded text and scope revisions, with no owner/project IDs rendered',()=>{
 const scope=create(NativeOwnerRuleScopeSchema,{ownerSession:id(1),level:NativeOwnerRuleLevel.TASK,projectId:id(2),projectGeneration:1n,taskId:id(3),taskRevision:9n});
 const v=create(NativeOwnerRulesViewSchema,{scope,savedRevision:7n,rules:['Only permitted work.','Use relative paths.']});
 const result=projectNativeOwnerRules(scope,v,'Selected task');
 assert.deepEqual(result,{level:'task',savedRevision:'7',title:'Selected task',rules:v.rules});
 assert(!JSON.stringify(result).includes(id(1))&&!JSON.stringify(result).includes(id(2))&&!JSON.stringify(result).includes(id(3)));
 for(const s of [{...scope,projectGeneration:2n},{...scope,taskRevision:10n},{...scope,ownerSession:id(4)}])assert.throws(()=>projectNativeOwnerRules(scope,{...v,scope:s}));
 assert.throws(()=>projectNativeOwnerRules(scope,{...v,savedRevision:0n}));assert.throws(()=>projectNativeOwnerRules(scope,{...v,rules:['a'.repeat(1025)]}));assert.throws(()=>projectNativeOwnerRules(scope,{...v,rules:Array(9).fill('rule')}));
 assert.equal(projectNativeOwnerRules(scope,v,id(3)).title,undefined);
});
test('owner settings scope change discards an in-flight older read, preserves global saved Rules',async()=>{
 const snapshots:AgentSettingsPanelMessage[]=[];
 const wire=create(AgentSettingsProfilesSchema,{settingsSession:id(1),viewId:id(2),roleReviewAvailable:false,globalResourcesAvailable:false,profiles:[]});
 let oldResolve:(v:any)=>void=()=>{};let startedResolve=()=>{};const started=new Promise<void>(r=>startedResolve=r);
 let next=false;
 const old=new Promise<any>(resolve=>oldResolve=resolve);
 const bridge=new NativeAgentSettingsBridge({isClosed:false,canReview:false,list:async()=>wire,changeRole:async()=>{throw Error('No edit authority')},readOwnerRules:async()=>({level:'global',savedRevision:'1',rules:['Global rule']})},'en-US',m=>snapshots.push(m),()=>{},async()=>{if(next)return [{level:'research',savedRevision:'2',title:'New Research',rules:['New rule']}];startedResolve();return old});
 try{
  const first=bridge.receive({version:1,type:'agent.settings.ready'});await started;bridge.invalidateScopedRules();oldResolve([{level:'task',savedRevision:'3',title:'Old task',rules:['Old rule']}]);assert(await first);
  const snapshot=()=>snapshots.filter((v):v is Extract<AgentSettingsPanelMessage,{type:'agent.settings.snapshot'}>=>v.type==='agent.settings.snapshot').at(-1)!.snapshot;
  assert.deepEqual(snapshot().ownerRules,[{level:'global',savedRevision:'1',rules:['Global rule']}]);
  next=true;await bridge.refreshScopedRules();assert.equal(snapshot().ownerRules?.[1]?.title,'New Research');
  bridge.invalidateScopedRules();assert.deepEqual(snapshot().ownerRules,[{level:'global',savedRevision:'1',rules:['Global rule']}]);
 }finally{bridge.dispose()}
});


test('main task Rules require exact retained Coordinator progress identity and revision',()=>{
 const expected=create(NativeResearchScopeSchema,{ownerSession:id(1),projectId:id(2),projectGeneration:1n,target:NativeResearchTarget.MAIN});
 const status=create(NativeResearchStatusSchema,{scope:expected,conversationId:id(3),revision:7n});
 assert.deepEqual(mainTaskRulesWitness(expected,status),{taskId:id(3),taskRevision:7n});
 assert.equal(mainTaskRulesWitness(expected,{...status,conversationId:undefined}),undefined);
 assert.equal(mainTaskRulesWitness(expected,{...status,revision:0n}),undefined);
 assert.equal(mainTaskRulesWitness(expected,{...status,scope:{...expected,projectGeneration:2n}}),undefined);
 assert.equal(mainTaskRulesWitness(expected,{...status,scope:{...expected,target:NativeResearchTarget.MANUAL}}),undefined);
});

import {NativeResearchBridge} from '../src/native_research_bridge';
import type {NativeResearchView,NativeResearchStatus} from '../../../ui/webview/src/native-research-contract';
test('native owner Rules read visibly serializes the existing composer without sending or clearing input',async()=>{
 const views:NativeResearchView[]=[],status:NativeResearchStatus={kind:'coordinator',title:'Research',role:'coordinator',state:{phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:false,workerReaped:false,archiveFailed:false},messages:[],hasMore:false};
 let calls=0,finish:()=>void=()=>{};const pending=new Promise<void>(resolve=>finish=resolve);
 const bridge=new NativeResearchBridge({isClosed:false,status:async()=>structuredClone(status),choices:async()=>[],control:async()=>{calls++;throw Error('No concurrent send')}},'en-US',async()=>undefined,async()=>undefined,v=>views.push(v),()=>{});
 try{await bridge.receive({version:1,type:'nativeResearch.ready'});const read=bridge.runNativeRead(()=>pending);
  assert.equal(views.at(-1)?.busy,true);await bridge.receive({version:1,type:'nativeResearch.intent',revision:views.at(-1)!.revision,operation:'send',text:'Retain this draft'});
  assert.equal(calls,0);finish();await read;assert.equal(views.at(-1)?.busy,false);assert.equal(views.at(-1)?.clearDraft,undefined);
 }finally{bridge.dispose()}
});
