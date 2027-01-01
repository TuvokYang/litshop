import test from 'node:test';
import assert from 'node:assert/strict';
import {NativeAgentSettingsOwnerController,decodeNativeAgentSettingsOwnerSnapshot,NativeAgentSettingsReadOnlyController,decodeNativeAgentSettingsReadOnlySnapshot} from '../dist/native-agent-settings-owner.js';
const binding='1'.repeat(64);
const cap={editRoles:false,editWorkspacePolicy:false,editResource:false,reviewPending:false,addProfile:false,editProfile:false,deleteProfile:false};
const profile={id:'profile-1',revision:3,name:'Actual profile',enabled:true,roles:['researcher']};
const snapshot=(revision=1,enabled=false)=>({version:1,viewId:'view-'+revision,revision,locale:'zh-CN',profiles:[profile],capabilities:{...cap,editRoles:enabled,addProfile:enabled,editProfile:enabled,deleteProfile:enabled},resources:[{id:'builtin.skills.author-skill',revision,level:'global',module:'skills',name:'编写技能',selected:true,effective:true,editable:false}],ownerRules:[{level:'global',savedRevision:'0',rules:[]}]});
const message=(s,token=binding)=>({version:1,type:'agent.settings.owner.snapshot',binding:token,snapshot:s});
const intent=(s,command={kind:'set_role',profileId:'profile-1',profileRevision:3,role:'researcher',enabled:false})=>({version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:undefined,requestId:'11111111-1111-4111-8111-111111111111',command});
function fixture(){
 let receive,cleared=0,current;
 const posts=[],updates=[];
 const port={binding,post:v=>posts.push(v),subscribe:f=>{receive=f;return()=>{receive=undefined}}};
 const controller=new NativeAgentSettingsOwnerController(port,{clear:()=>{cleared++;current=undefined},update:s=>{updates.push(s);current=s;return true}});
 return {controller,port,posts,updates,receive:v=>receive?.(v),current:()=>current,cleared:()=>cleared};
}
test('native global settings uses actual saved rows only, rejects research/task/MCP/approval additions',()=>{
 const s=snapshot();
 assert.deepEqual(decodeNativeAgentSettingsOwnerSnapshot(s),s);
 for(const other of [
  {...s,scope:{projectId:'p',generation:1}},
  {...s,ownerRules:[{level:'task',savedRevision:'2',rules:['x']}]},
  {...s,resources:[{...s.resources[0],module:'mcp'}]},
  {...s,resources:[{...s.resources[0],applied:true}]},
  {...s,capabilities:{...s.capabilities,editResource:true}},
  {...s,capabilities:{...s.capabilities,editWorkspacePolicy:true}},
  {...s,profiles:[{...profile,path:'/private'}]},
  {...s,profiles:undefined},
 ])assert.equal(decodeNativeAgentSettingsOwnerSnapshot(other),undefined);
});
test('owner scope, monotonic snapshot and one-use exact native form intent; no fake save',()=>{
 const f=fixture();f.controller.read();
 assert.deepEqual(f.posts,[{version:1,type:'agent.settings.owner.read',binding}]);
 const first=snapshot(1,false);f.receive(message(first,'2'.repeat(64)));assert.equal(f.current(),undefined);
 f.receive(message(first));assert.deepEqual(f.current(),first);
 assert.equal(f.controller.request(intent(first)),false);
 const second=snapshot(2,true);f.receive(message(second));
 const good=intent(second);
 for(const bad of [{...good,expectedRevision:1},{...good,command:{...good.command,profileRevision:2}},
  {...good,command:{...good.command,enabled:true}},{...good,command:{...good.command,approved:true}},
  {...good,command:{kind:'answer_permission',reviewId:'foo',reviewRevision:1,optionId:'approve'}},
  {...good,requestId:'non-uuid'},{...good,scope:{projectId:'foreign',generation:1}}])assert.equal(f.controller.request(bad),false);
 assert.equal(f.controller.request(good),true);assert.equal(f.controller.request(good),false);
 assert.deepEqual(f.posts[1],{version:1,type:'agent.settings.owner.request',binding,intent:{version:1,type:'agent.settings.review',viewId:second.viewId,expectedRevision:2,requestId:good.requestId,command:good.command}});
 assert.deepEqual(f.current().profiles[0].roles,['researcher']); // no optimistic saved role
 f.receive({version:1,type:'agent.settings.owner.review-ended',binding,viewId:second.viewId,requestId:'22222222-2222-4222-8222-222222222222'});
 assert.equal(f.current().revision,2);
 f.receive({version:1,type:'agent.settings.owner.review-ended',binding,viewId:second.viewId,requestId:good.requestId});
 assert.equal(f.current(),undefined);assert.equal(f.controller.request(good),false);
 f.receive(message(second));assert.equal(f.current(),undefined);
 f.receive(message(snapshot(3,true)));assert.equal(f.current().revision,3);
 f.receive({version:1,type:'agent.settings.owner.clear',binding,revision:2});assert.equal(f.current().revision,3);
 f.receive({version:1,type:'agent.settings.owner.clear',binding,revision:3});assert.equal(f.current(),undefined);
 f.receive(message(snapshot(3)));assert.equal(f.current(),undefined);
 f.controller.dispose();f.receive(message(snapshot(4)));assert.equal(f.current(),undefined);
});
test('transport uncertainty keeps exact request pending, no retry or optimistic change',()=>{
 const f=fixture();const s=snapshot(1,true);f.receive(message(s));
 f.port.post=()=>{throw Error('unknown admission')};
 assert.equal(f.controller.request(intent(s)),false);assert.equal(f.controller.request(intent(s)),false);
 assert.deepEqual(f.current().profiles[0].roles,['researcher']);
});

test('actual native read-only settings projection retains saved rows but never action flags or foreign scope',()=>{
 const s=snapshot(7);
 assert.deepEqual(decodeNativeAgentSettingsReadOnlySnapshot(s),s);
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot(snapshot(7,true)),undefined,'native form flags require a separate owner handoff');
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot({...s,scope:{projectId:'foreign',generation:1}}),undefined);
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot({...s,resources:[{...s.resources[0],module:'mcp'}]}),undefined);
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot({...s,ownerRules:[{level:'task',savedRevision:'1',rules:['private']}]}),undefined);
});
test('actual read-only settings controller serial view lifecycle; stale, denied, and disposed reads have no effect',async()=>{
 let current,clears=0;
 const pending=[],updates=[];
 const controller=new NativeAgentSettingsReadOnlyController({read:signal=>new Promise((resolve,reject)=>pending.push({signal,resolve,reject}))},{
  clear:()=>{current=undefined;clears++},update:s=>{updates.push(s);current=s;return true}
 });
 const first=controller.read(),second=controller.read();
 assert(pending[0].signal.aborted);assert.equal(current,undefined);
 pending[0].resolve(snapshot(99));assert.equal(await first,false);
 pending[1].resolve(snapshot(1));assert.equal(await second,true);assert.equal(current.revision,1);
 const denied=controller.read();assert.equal(current,undefined);pending[2].resolve(snapshot(2,true));
 assert.equal(await denied,false);assert.equal(current,undefined);
 const replay=controller.read();pending[3].resolve(snapshot(1));assert.equal(await replay,false);
 const fresh=controller.read();pending[4].resolve(snapshot(3));assert.equal(await fresh,true);assert.equal(current.revision,3);
 const failed=controller.read();pending[5].reject(Error('unavailable'));assert.equal(await failed,false);assert.equal(current,undefined);
 const closing=controller.read();controller.dispose();assert(pending[6].signal.aborted);pending[6].resolve(snapshot(4));assert.equal(await closing,false);
 assert.equal(await controller.read(),false);assert.deepEqual(updates.map(s=>s.revision),[1,3]);assert(clears>=7);
});
