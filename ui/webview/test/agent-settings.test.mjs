import test from 'node:test';
import assert from 'node:assert/strict';
import {settingsModules,agentRoles,researchAgentRoles,decodeAgentSettings,matchSettingsIntent} from '../dist/agent-settings-contract.js';
const caps={editRoles:true,editWorkspacePolicy:true,editResource:true,reviewPending:false,addProfile:true,editProfile:true,deleteProfile:true};
const snapshot=()=>({version:1,viewId:'owned-view',revision:5,locale:'zh-CN',scope:{projectId:'p',generation:4,workspaceId:'w',taskId:'t',taskRevision:7},capabilities:{...caps},profiles:[{id:'profile',revision:2,name:'Configured profile',enabled:true,roles:['coordinator','executor','verifier','writer','reviewer'],contextBudget:128000,transport:'native',toolCount:4,policies:{edit:'reviewer'}}],resources:[{id:'s-g',revision:1,name:'Evidence',module:'skills',level:'global',selected:true,effective:true,editable:true},{id:'s-w',revision:3,name:'Evidence',module:'skills',level:'workspace',selected:true,effective:false,editable:true},{id:'s-t',revision:7,name:'Evidence',module:'skills',level:'task',selected:false,effective:false,editable:true}],workspacePolicy:[{operation:'read',inside:true,outside:false,insideEditable:true,outsideEditable:false,effectiveInside:false},{operation:'edit',inside:true,outside:false,insideEditable:true,outsideEditable:false,mode:'scoped_auto',allowedModes:['manual','scoped_auto','reviewer'],reviewerAvailable:false},{operation:'execute',inside:true,outside:false,insideEditable:false,outsideEditable:false,effectiveInside:false},{operation:'delete',inside:false,outside:false,insideEditable:false,outsideEditable:false}]});
const intent=(s,command)=>({version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,scope:s.scope,requestId:'r-1',command});
test('settings channel rejects invented owner authority, fields and private paths',()=>{
 const s=snapshot();assert.equal(decodeAgentSettings(s,true),s);assert.equal(decodeAgentSettings(s,false),undefined);
 const stillApplied=snapshot();stillApplied.resources[2].applied=true;assert.equal(decodeAgentSettings(stillApplied,true),stillApplied);
 const empty={version:1,viewId:'progress',revision:1,locale:'zh-CN',capabilities:Object.fromEntries(Object.keys(caps).map(k=>[k,false]))};assert.equal(decodeAgentSettings(empty,false),empty);
 for(const set of [
  s=>{s.profiles[0].program='/private/exe'},s=>{s.profiles[0].environment={TOKEN:'private'}},s=>{s.profiles[0].modelChoices=['invented']},s=>{s.resources[0].sourcePath='/private/skills'},s=>{s.resources[0].rawPrompt='secret'},s=>{s.workspacePolicy[0].granted=true},s=>{s.scope.taskRevision=undefined},s=>{s.scope.workspaceId=undefined},s=>{s.resources[2].effective=true},s=>{s.capabilities.editResource=false},s=>{s.profiles[0].roles.push('writer')},s=>{s.capabilities.extra=true}
 ]){const forged=snapshot();set(forged);assert.equal(decodeAgentSettings(forged,true),undefined,JSON.stringify(forged));}
});
test('profile, policy and resource edits are exact review intents, never direct effects',()=>{
 const s=snapshot(),match=c=>matchSettingsIntent(s,intent(s,c),true);
 assert.ok(match({kind:'set_role',profileId:'profile',profileRevision:2,role:'writer',enabled:false}));
 assert.equal(match({kind:'set_role',profileId:'profile',profileRevision:1,role:'writer',enabled:false}),undefined);
 assert.ok(match({kind:'set_workspace_policy',operation:'edit',scope:'inside',enabled:false}));
 assert.equal(match({kind:'set_workspace_policy',operation:'edit',scope:'outside',enabled:true}),undefined);
 assert.equal(match({kind:'set_workspace_policy',operation:'execute',scope:'inside',enabled:false}),undefined); // unsupported in this snapshot
 assert.ok(match({kind:'set_policy_mode',operation:'edit',mode:'manual'}));
 assert.equal(match({kind:'set_policy_mode',operation:'edit',mode:'reviewer'}),undefined); // no independently ready reviewer
 assert.ok(match({kind:'set_resource',resourceId:'s-t',resourceRevision:7,level:'task',enabled:true}));
 assert.equal(match({kind:'set_resource',resourceId:'s-t',resourceRevision:7,level:'global',enabled:true}),undefined);
 assert.equal(match({kind:'set_resource',resourceId:'s-t',resourceRevision:6,level:'task',enabled:true}),undefined);
 const c={kind:'set_resource',resourceId:'s-t',resourceRevision:7,level:'task',enabled:true};
 assert.equal(matchSettingsIntent(s,{...intent(s,c),scope:{...s.scope,taskRevision:8}},true),undefined);
 assert.equal(matchSettingsIntent(s,{...intent(s,c),expectedRevision:4},true),undefined);
 assert.equal(matchSettingsIntent(s,intent(s,c),false),undefined);
 assert.equal(match({...c,grant:true}),undefined);
 assert.equal(s.resources[2].selected,false); // matcher never commits
});
test('compact approval requires exact reviewed call and option, no raw JSON field',()=>{
 const s=snapshot();s.capabilities.reviewPending=true;s.pending={id:'call',revision:9,operation:'delete',title:'Remove file',target:'output.csv',scope:'inside',description:'Recoverable local operation',options:[{id:'deny',label:'Cancel'},{id:'approve',label:'Allow'}]};
 assert.equal(decodeAgentSettings(s,true),s);const c={kind:'answer_permission',reviewId:'call',reviewRevision:9,optionId:'approve'};
 assert.ok(matchSettingsIntent(s,intent(s,c),true));assert.equal(matchSettingsIntent(s,intent(s,{...c,reviewRevision:8}),true),undefined);assert.equal(matchSettingsIntent(s,intent(s,{...c,optionId:'always'}),true),undefined);
 assert.equal(decodeAgentSettings({...s,pending:{...s.pending,rawJson:{secret:true}}},true),undefined);
});

test('owner projection carries bounded display metadata, rules and real module ordering',()=>{
 assert.deepEqual(settingsModules,['models','mcp','skills','workflows','rules']);
 const s=snapshot(),p=s.profiles[0];
 Object.assign(p,{model:'gpt-5',thinking:'high',modelConfigured:true,thinkingConfigured:true,connection:{kind:'managed',timeoutSeconds:90,workingDirectory:'temporary',environmentRefCount:2,persistentAuth:true,requireOsIsolation:true,osIsolationAvailable:false},prompt:{template:'evidence',customConfigured:true},network:{mode:'explicit',source:'profile'}});
 s.resources.push({id:'rules-global',revision:2,name:'Owner rule',module:'rules',level:'global',selected:true,effective:true,editable:false});
 assert.equal(decodeAgentSettings(s,true),s);
 assert.equal(decodeAgentSettings(s,false),undefined);
 for(const mutate of [
  p=>{p.connection.cwd='/Users/private'},p=>{p.prompt.raw='secret'},p=>{p.network.url='secret'},p=>{p.model='/Users/private'},p=>{p.thinking='x\nsecret'},p=>{p.connection.timeoutSeconds=-1},p=>{p.prompt.template='unexpected'},
 ]){const copy=structuredClone(s);mutate(copy.profiles[0]);assert.equal(decodeAgentSettings(copy,true),undefined);}
 const r=s.resources.at(-1);assert.equal(matchSettingsIntent(s,intent(s,{kind:'set_resource',resourceId:r.id,resourceRevision:r.revision,level:r.level,enabled:false}),true),undefined);
});

test('reader roles are real profile eligibility and never research routing roles',()=>{
  assert.deepEqual(researchAgentRoles,['coordinator','executor','verifier','writer','reviewer']);
  assert.deepEqual(agentRoles,[...researchAgentRoles,'translator','assistant']);
  const s=snapshot();s.profiles[0].roles=[...agentRoles];
  assert.equal(decodeAgentSettings(s,true),s);
  for(const role of ['translator','assistant']){
    const command={kind:'set_role',profileId:'profile',profileRevision:2,role,enabled:false};
    assert.equal(matchSettingsIntent(s,intent(s,command),true),command);
    assert.equal(matchSettingsIntent(s,intent(s,{...command,profileRevision:1}),true),undefined);
    assert.equal(matchSettingsIntent(s,intent(s,{...command,enabled:true}),true),undefined);
    assert.equal(matchSettingsIntent(s,intent(s,command),false),undefined);
    // A reader profile flag can never smuggle a sixth research task role.
    const forged=structuredClone(s);forged.roleBindings=[{id:'binding',revision:1,role,name:'Reader',profileId:'profile',profileRevision:2,preferred:true,available:true}];
    assert.equal(decodeAgentSettings(forged,true),undefined);
  }
  const old=snapshot();assert.equal(decodeAgentSettings(old,true),old);
  assert.equal(matchSettingsIntent(old,intent(old,{kind:'set_role',profileId:'profile',profileRevision:2,role:'translator',enabled:true}),true)?.role,'translator');
});
