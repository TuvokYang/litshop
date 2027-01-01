import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,readFile,rm,cp} from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {canonicalAgentSettingsLaunch,NativeAgentSettingsClient,settingsProjection} from '../src/agent_settings_native';
import {NativeAgentSettingsBridge,type AgentSettingsPanelMessage} from '../src/agent_settings_bridge';
import {ApplicationClient,canonicalScope,PreviewAvailability} from '../src/rpc';
import type {SettingsSnapshot,SettingsCommand} from '../../../ui/webview/src/agent-settings-contract';
const intent=(s:SettingsSnapshot,command:SettingsCommand,requestId='request-1')=>({version:1,type:'agent.settings.review',viewId:s.viewId,expectedRevision:s.revision,requestId,command});
async function synthetic(mode:string){
 const dir=await mkdtemp(path.join(os.tmpdir(),'litshop-test-owner-settings-')),library=path.join(dir,'library'),configRoot=path.join(dir,'config'),executable=path.join(dir,'litshopd');
 await mkdir(library);await mkdir(configRoot);await writeFile(path.join(configRoot,'fixture-mode'),mode);
 await writeFile(executable,'#!'+process.execPath+'\nrequire('+JSON.stringify(path.join(__dirname,'agent_settings_peer.js'))+')\n',{mode:0o700});
 return {dir,library,configRoot,executable};
}
test('native owner panel bridge issues exact reviewed role request, rejects stale/replay/other controls', {skip:process.platform==='win32'},async()=>{
 const f=await synthetic('normal');let client:NativeAgentSettingsClient|undefined;
 try{
  const approvals:boolean[]=[];let allow=false;
  client=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch(f,f.configRoot,true),{confirm:async r=>{assert.deepEqual(r,{profileName:'Synthetic native profile',role:'writer',previous:true,enabled:false});approvals.push(allow);return allow}});
  const messages:AgentSettingsPanelMessage[]=[],notices:string[]=[];
  const bridge=new NativeAgentSettingsBridge(client,'zh-CN',m=>messages.push(m),m=>notices.push(m));
  assert.equal(await bridge.receive({version:1,type:'agent.settings.ready'}),true);
  const snapshot=()=>messages.filter((m):m is Extract<AgentSettingsPanelMessage,{type:'agent.settings.snapshot'}>=>m.type==='agent.settings.snapshot').at(-1)!.snapshot;
  let s=snapshot();assert.equal(s.profiles![0].contextBudget,128000);
  const o=s.profiles![0].modelOverview!;assert.equal(o.source,'catalog_reference');assert.equal(o.contextWindow,200000);assert.equal(o.maxOutputTokens,32000);
  assert.equal(o.capabilities.image_input,true);assert.equal(o.capabilities.audio_input,false);assert.equal(o.capabilities.web_search,true);assert.equal(o.capabilities.video_output,false);
  assert.equal(o.acpPromptCapabilities,undefined);assert.equal(o.offerId,undefined);assert.deepEqual(o.priceInfo,[]);
assert.equal(s.capabilities.editRoles,true);assert.equal(s.capabilities.editResource,false);
  const cmd:SettingsCommand={kind:'set_role',profileId:'synthetic',profileRevision:1,role:'writer',enabled:false},first=intent(s,cmd);
  assert.equal(await bridge.receive(intent(s,{kind:'set_workspace_policy',operation:'execute',scope:'inside',enabled:true})),false);
  assert.equal(await bridge.receive({...first,expectedRevision:s.revision+1}),false);
  assert.equal(await bridge.receive(first),true);assert.deepEqual(approvals,[false]);assert.ok(snapshot().profiles![0].roles.includes('writer'));
  assert.equal(await bridge.receive(first),false);
  s=snapshot();allow=true;assert.equal(await bridge.receive(intent(s,cmd,'request-2')),true);
  assert.deepEqual(approvals,[false,true]);assert.equal(snapshot().profiles![0].revision,2);assert.ok(!snapshot().profiles![0].roles.includes('writer'));assert.equal(notices.length,0);
  bridge.dispose();assert.equal(await bridge.receive(intent(snapshot(),cmd,'request-3')),false);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('native reader and researcher role edits keep independent exact profile revisions', {skip:process.platform==='win32'},async()=>{
 const f=await synthetic('normal');let client:NativeAgentSettingsClient|undefined;
 try{
  const seen:string[]=[];
  client=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch(f,f.configRoot,true),{confirm:async r=>{assert.equal(r.previous,true);assert.equal(r.enabled,false);seen.push(r.role);return true}});
  const rows=await client.list(),initial=settingsProjection(rows,rows.settingsSession,true,1,'zh-CN').profiles![0];
  assert.deepEqual(initial.roles,['coordinator','executor','verifier','writer','reviewer','translator','assistant','researcher']);
  const changed=await client.changeRole(rows,'synthetic',1,'translator',false);
  assert.equal(changed.applied,true);assert.equal(changed.snapshot!.profiles[0].revision,2n);
  const second=await client.list(),after=settingsProjection(second,second.settingsSession,true,2,'zh-CN').profiles![0];
  assert.equal(after.roles.includes('translator'),false);assert.equal(after.roles.includes('assistant'),true);
  await assert.rejects(client.changeRole(second,'synthetic',1,'assistant',false));
  const result=await client.changeRole(second,'synthetic',2,'assistant',false);
  assert.equal(result.applied,true);
  const held=await client.list(),profile=settingsProjection(held,held.settingsSession,true,3,'zh-CN').profiles![0];
  assert.deepEqual(profile.roles,['coordinator','executor','verifier','writer','reviewer','researcher']);
  await assert.rejects(client.changeRole(held,'synthetic',2,'researcher',false));
  assert.equal((await client.changeRole(held,'synthetic',3,'researcher',false)).applied,true);
  const final=await client.list(),finalProfile=settingsProjection(final,final.settingsSession,true,4,'zh-CN').profiles![0];
  assert.deepEqual(finalProfile.roles,['coordinator','executor','verifier','writer','reviewer']);assert.deepEqual(seen,['translator','assistant','researcher']);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('ordinary connection rejects owner capability and forged native reverse role never asks or approves', {skip:process.platform==='win32'},async()=>{
 const f=await synthetic('forged');let client:NativeAgentSettingsClient|undefined;
 try{
  await assert.rejects(ApplicationClient.connect(await canonicalScope(f),{preview:()=>PreviewAvailability.UNSUPPORTED}),/Owner settings unavailable/);
  let prompts=0;
  client=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch(f,f.configRoot,true),{confirm:async()=>{prompts++;return true}});
  const rows=await client.list();await assert.rejects(client.changeRole(rows,'synthetic',1,'writer',false));assert.equal(prompts,0);assert.equal(client.isClosed,true);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('panel disconnect during native modal cannot disclose late approval', {skip:process.platform==='win32'},async()=>{
 const f=await synthetic('normal');let client:NativeAgentSettingsClient|undefined;
 try{
  let entered!:()=>void,finish!:()=>void;const started=new Promise<void>(r=>entered=r),decision=new Promise<boolean>(r=>finish=()=>r(true));
  client=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch(f,f.configRoot,true),{confirm:async()=>{entered();return decision}});
  const rows=await client.list();
  const changing=client.changeRole(rows,'synthetic',1,'writer',false);
  const denied=assert.rejects(changing);await started;await client.dispose();finish();await denied;
  assert.equal(client.isClosed,true);
 }finally{await client?.dispose();await rm(f.dir,{recursive:true,force:true})}
});
test('actual Rust owner daemon receives native TS list and review on isolated synthetic registry', {skip:!process.env.LITSHOP_TEST_OWNER_DAEMON||!process.env.LITSHOP_TEST_OWNER_LIBRARY},async()=>{
 const fixture=await mkdtemp(path.join(os.tmpdir(),'litshop-native-real-owner-')),library=path.join(fixture,'library'),configRoot=path.join(fixture,'config');
 const executable=process.env.LITSHOP_TEST_OWNER_DAEMON!,source=process.env.LITSHOP_TEST_OWNER_LIBRARY!;
 let reader:NativeAgentSettingsClient|undefined,writer:NativeAgentSettingsClient|undefined;
 const profileId='synthetic-profile',registry=path.join(configRoot,'agent-profiles.json');
 try{
  await cp(source,library,{recursive:true});await mkdir(configRoot);
  const baseProfile={id:profileId,revision:1,name:'Synthetic actual profile',program:executable,args:[],cwd:null,environment_refs:[],timeout_seconds:180,context_budget:128000,enabled:true,roles:{coordinator:true,executor:true,verifier:true,writer:true,reviewer:true},research_access:'off',research_tools:[],custom_prompt:'PRIVATE_TEST_MARKER',config_choices:[{id:'model',value:'gpt-6.3-astra'}]};
  const models=['gemini-4-carbon','gemini-4-neon','gemini-helium'];
  await writeFile(registry,JSON.stringify({format_version:4,profiles:[baseProfile,...models.map((model,i)=>({...baseProfile,id:'catalog-gemini-'+i,name:'Gemini reference '+i,config_choices:[{id:'model',value:model}]}))],default_id:null}),{mode:0o600});
  const original=await readFile(registry);let approved=false,prompts=0;
  const host={confirm:async(r:Readonly<{profileName:string;role:string;previous:boolean;enabled:boolean}>)=>{assert.deepEqual(r,{profileName:'Synthetic actual profile',role:'writer',previous:true,enabled:false});prompts++;return approved}};
  reader=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch({executable,library},configRoot,false),host);
  const read=await reader.list(),view=settingsProjection(read,read.settingsSession,false,1,'en-US');
  const selected=view.profiles!.find(p=>p.id===profileId)!;assert.equal(selected.name,'Synthetic actual profile');assert.equal(selected.contextBudget,128000);assert.equal(view.capabilities.editRoles,false);assert.ok(!JSON.stringify(view).includes('PRIVATE_TEST_MARKER'));assert.ok(!JSON.stringify(view).includes(executable));
  const reference=selected.modelOverview;assert(reference?.catalogReference&&!reference.offerId&&!reference.priceInfo.length);assert.equal(reference.model,'gpt-6.3-astra');
  const offer=reference.catalogReference.offers.find(p=>p.providerId==='openai');assert(offer&&!offer.pricesTruncated&&offer.publicBaseUrl==='https://api.openai.com/v1'&&offer.priceInfo.length>0);
  for(const model of models){
    const o=view.profiles!.find(p=>p.modelOverview?.model===model)?.modelOverview;
    assert(o?.catalogLongDecode&&o.catalogReference&&!o.offerId&&!o.priceInfo.length);assert.equal(o.maxOutputTokens,65536);assert.equal(o.contextWindow,1048576);
    assert.deepEqual(o.catalogLongDecode,{defaultMaxOutputTokens:65536,conditionalMaxOutputTokens:1048576,sharedContextTokens:1048576});
    const google=o.catalogReference.offers.find(p=>p.providerId==='google');assert(google);assert.equal(google.maxOutputTokens,65536);assert.deepEqual(google.catalogLongDecode,o.catalogLongDecode);
  }


  const globalRules=await reader.readOwnerRules();assert.deepEqual(globalRules,{level:'global',savedRevision:'0',rules:[]});
  await assert.rejects(reader.changeRole(read,profileId,1,'writer',false));assert.equal(prompts,0);await reader.dispose();reader=undefined;
  writer=await NativeAgentSettingsClient.connect(await canonicalAgentSettingsLaunch({executable,library},configRoot,true),host);
  const first=await writer.list(),denied=await writer.changeRole(first,profileId,1,'writer',false);
  assert.equal(denied.applied,false);assert.deepEqual(await readFile(registry),original);
  await assert.rejects(writer.changeRole(first,profileId,1,'writer',false));assert.equal(prompts,1);
  approved=true;const result=await writer.changeRole(await writer.list(),profileId,1,'writer',false);
  assert.equal(result.applied,true);assert.equal(result.snapshot!.profiles.find(p=>p.id===profileId)?.revision,2n);assert.equal(prompts,2);
  const saved=JSON.parse(await readFile(registry,'utf8')).profiles.find((p:any)=>p.id===profileId)!;assert.equal(saved.roles.writer,false);assert.equal(saved.roles.reviewer,true);assert.equal(saved.custom_prompt,'PRIVATE_TEST_MARKER');assert.deepEqual(saved.research_tools,[]);
 }finally{await reader?.dispose();await writer?.dispose();await rm(fixture,{recursive:true,force:true})}
});
