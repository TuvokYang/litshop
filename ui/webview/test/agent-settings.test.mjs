import test from 'node:test';
import assert from 'node:assert/strict';
import {settingsModules,agentRoles,researchAgentRoles,modelCapabilityKeys,compactModelLimits,publicModelLabel,validAgentModelOverview,decodeAgentSettings,matchSettingsIntent} from '../dist/agent-settings-contract.js';
test('condensed model limits retain scalar provenance and exact normal output without guessing host budget',()=>{
 const mixed={source:'acp_with_catalog_reference',contextWindow:200000,contextSource:'acp',maxOutputTokens:32000,maxOutputSource:'catalog_reference',capabilities:{},priceInfo:[]};
 assert.deepEqual(compactModelLimits(mixed,'zh-CN'),[
  {text:'上下文 200.00k ACP',detail:'上下文: 200,000 tokens · ACP 报告'},
  {text:'最大输出 32.00k 参考',detail:'最大输出: 32,000 tokens · 目录参考'}
 ]);
 const gemini={...mixed,contextWindow:1048576,maxOutputTokens:65536,catalogLongDecode:{defaultMaxOutputTokens:65536,conditionalMaxOutputTokens:1048576,sharedContextTokens:1048576}};
 const rows=compactModelLimits(gemini,'en-US');assert.equal(rows[0].text,'Context 1.05M ACP');assert.equal(rows[1].text,'Default output 65,536 Ref');assert.equal(rows[1].detail,'Default output: 65,536 tokens · Catalog reference');
 assert.equal(compactModelLimits({...gemini,maxOutputSource:'acp',maxOutputTokens:8192},'en-US')[1].text,'Max output 8.19k ACP');
 assert.deepEqual(compactModelLimits({source:'acp',contextBudget:128000,capabilities:{},priceInfo:[]},'en-US'),[]);
 assert.deepEqual(compactModelLimits({...mixed,contextSource:undefined,maxOutputSource:'acp_with_catalog_reference'},'en-US'),[]);
 assert.equal(compactModelLimits({...mixed,contextWindow:1e9,maxOutputTokens:NaN},'en-US')[0].text,'Context 1.00B ACP');
 assert.equal(compactModelLimits({...gemini,maxOutputTokens:1048576},'en-US').length,1);
 assert.deepEqual(compactModelLimits(undefined,'en-US'),[]);
});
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
  assert.deepEqual(researchAgentRoles,['coordinator','executor','verifier','writer','reviewer','researcher']);
  assert.deepEqual(agentRoles,['coordinator','executor','verifier','writer','reviewer','translator','assistant','researcher']);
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
  const role='researcher',researchCommand={kind:'set_role',profileId:'profile',profileRevision:2,role,enabled:false};
  assert.equal(matchSettingsIntent(s,intent(s,researchCommand),true),researchCommand);
  const bound=structuredClone(s);bound.roleBindings=[{id:'binding',revision:1,role,name:'Researcher',profileId:'profile',profileRevision:2,preferred:true,available:true}];
  assert.equal(decodeAgentSettings(bound,true),bound);
  for(const invalidRole of ['custom','unknown','assistant']){const invalid=structuredClone(bound);invalid.roleBindings[0].role=invalidRole;assert.equal(decodeAgentSettings(invalid,true),undefined);}
  const old=snapshot();assert.equal(decodeAgentSettings(old,true),old);
  assert.equal(matchSettingsIntent(old,intent(old,{kind:'set_role',profileId:'profile',profileRevision:2,role:'translator',enabled:true}),true)?.role,'translator');
});

test('owner model overview is bounded typed reference, with explicit live ACP provenance',()=>{
 const s=snapshot(),p=s.profiles[0];p.modelOverview={model:'gpt-5',contextWindow:200000,contextSource:'acp',maxOutputTokens:32000,maxOutputSource:'catalog_reference',source:'acp_with_catalog_reference',capabilities:{image_input:true,image_output:false,web_fetch:true,tool_calling:true,parallel_tool_calling:true},capabilitySource:'catalog_reference',acpPromptCapabilities:{text:true,image:false,audio:true,embeddedContext:false},priceInfo:[]};
 assert.equal(validAgentModelOverview(p.modelOverview),true);assert.equal(decodeAgentSettings(s,true),s);assert.equal(decodeAgentSettings(s,false),undefined);
 assert.ok(modelCapabilityKeys.includes('web_search')&&modelCapabilityKeys.includes('rerank')&&modelCapabilityKeys.includes('asr'));
 for(const model of ['gpt-6.2-sol','gemini-4-carbon','gemini-helium','gpt-transcribe','gpt-realtime-2.1-mini','claude-fable-5-2','gemini-3.8-flash-tts','claude-opus-5-6-20261231'])assert.ok(publicModelLabel(model),model);
 assert.equal(publicModelLabel('gpt-unknown-private-marker'),false);assert.equal(publicModelLabel('gpt-5-20269999'),false);
 for(const mutate of [
  o=>{o.contextSource=undefined},o=>{o.contextWindow=0},o=>{o.maxOutputSource='acp_with_catalog_reference'},o=>{o.source='catalog_reference'},
  o=>{o.model='private-secret-xyz'},o=>{o.capabilities={raw:'EXPLICIT_PRIVATE'}},o=>{o.capabilities={image_input:null}},o=>{o.capabilitySource='acp'},
  o=>{o.acpPromptCapabilities.raw='/private/path'},o=>{o.offerId={providerId:'/private',apiModelId:'gpt-5'}},
  o=>{o.priceInfo=[{meter:'input',currency:'USD',rateMicrosPerMillionTokens:123,source:'catalog_reference'}]},
 ]){
  const f=structuredClone(s);mutate(f.profiles[0].modelOverview);assert.equal(decodeAgentSettings(f,true),undefined);
 }
 const reference={model:'gpt-5',source:'catalog_reference',contextWindow:128000,contextSource:'catalog_reference',capabilities:{realtime:false,reasoning:true},capabilitySource:'catalog_reference',priceInfo:[]};
 assert.ok(validAgentModelOverview(reference));
 const priced={...reference,offerId:{providerId:'official',apiModelId:'gpt-5'},priceInfo:[{meter:'input',rateMicrosPerMillionTokens:0,currency:'USD',contextMinTokens:0,contextMaxTokensExclusive:100000,timeStartMinute:0,timeEndMinute:1440,weekdayMask:31,source:'catalog_reference',timezone:'America/New_York'}]};
 assert.ok(validAgentModelOverview(priced));assert.equal(validAgentModelOverview({...priced,priceInfo:[{...priced.priceInfo[0],source:'acp'}]}),false);
});

test('exact catalog offer candidates are separate from selected ACP and enforce public URL, both axes, ambiguity and cap',()=>{
 const price={meter:'input',rateMicrosPerMillionTokens:1234567,currency:'CNY',contextMinTokens:100000,contextMaxTokensExclusive:200000,timeStartMinute:1320,timeEndMinute:360,weekdayMask:31,timezone:'UTC',source:'catalog_reference'};
 const offer={providerId:'deepseek',providerName:'DeepSeek API',publicBaseUrl:'https://api.deepseek.com',apiModelId:'deepseek-v4-pro',contextWindow:200000,maxOutputTokens:32000,capabilityOverrides:{tool_calling:true},priceInfo:[price],pricesTruncated:false};
 const ref={modelVendor:'DeepSeek',modelName:'DeepSeek V4 Pro',ambiguous:false,truncated:false,offers:[offer]};
 const view={model:'deepseek-v4-pro',source:'acp_with_catalog_reference',contextWindow:300000,contextSource:'acp',capabilities:{},priceInfo:[],catalogReference:ref};
 assert.ok(validAgentModelOverview(view));
 assert.ok(validAgentModelOverview({...view,catalogReference:{...ref,modelVendor:'公开模型 Café カタカナ',offers:[{...offer,priceInfo:[{...price,timezone:'Region/'+'A'.repeat(80)}]}]}}));
 assert.equal(validAgentModelOverview({...view,catalogReference:{...ref,modelVendor:'e\u0301'}}),false);
 assert.equal(validAgentModelOverview({...view,catalogReference:{...ref,modelVendor:'foo\u202e'}}),false);
 assert.equal(view.offerId,undefined);
 const invalid=(change)=>assert.equal(validAgentModelOverview({...view,catalogReference:{...ref,...change}}),false);
 invalid({offers:[{...offer,publicBaseUrl:'https://localhost/api'}]});
 invalid({offers:[{...offer,publicBaseUrl:'https://api.deepseek.com/private?token=secret'}]});
 invalid({offers:[{...offer,apiModelId:'deepseek-flash'}]});
 invalid({offers:[offer,offer]});
 invalid({offers:[{...offer,priceInfo:Array(64).fill(price)}]});
 invalid({ambiguous:true});
 invalid({offers:[{...offer,pricesTruncated:true}]});
 invalid({offers:[{...offer,priceInfo:[{...price,timeEndMinute:1320}]}]});
 assert.ok(validAgentModelOverview({...view,catalogReference:{ambiguous:true,truncated:false,offers:[]}}));
 assert.ok(validAgentModelOverview({...view,catalogReference:{...ref,truncated:true,offers:[{...offer,pricesTruncated:true}]}}));
 assert.ok(validAgentModelOverview({...view,catalogReference:{...ref,offers:[{...offer,priceInfo:[{...price,rateMicrosPerMillionTokens:undefined}]}]}}));
 assert.equal(validAgentModelOverview({...view,source:'acp'}),false);
});

test('every exact Gemini catalog identity separates ordinary max output from long-decode and live ACP facts',()=>{
 for(const model of ['gemini-4-carbon','gemini-4-neon','gemini-helium']){
  const qualifier={defaultMaxOutputTokens:65536,conditionalMaxOutputTokens:1048576,sharedContextTokens:1048576};
  const offer={providerId:'google',apiModelId:model,contextWindow:1048576,maxOutputTokens:65536,capabilityOverrides:{},priceInfo:[],pricesTruncated:false,catalogLongDecode:qualifier};
  const ref={model,source:'catalog_reference',contextWindow:1048576,contextSource:'catalog_reference',maxOutputTokens:65536,maxOutputSource:'catalog_reference',capabilities:{},priceInfo:[],catalogLongDecode:qualifier,catalogReference:{ambiguous:false,truncated:false,offers:[offer]}};
  assert.ok(validAgentModelOverview(ref));assert.equal(ref.offerId,undefined);
  assert.equal(validAgentModelOverview({...ref,maxOutputTokens:1048576}),false);
  assert.equal(validAgentModelOverview({...ref,catalogLongDecode:{...qualifier,sharedContextTokens:100000}}),false);
  assert.equal(validAgentModelOverview({...ref,catalogReference:{...ref.catalogReference,offers:[{...offer,maxOutputTokens:1048576}]}}),false);
  assert.ok(validAgentModelOverview({...ref,source:'acp_with_catalog_reference',maxOutputTokens:4096,maxOutputSource:'acp',contextWindow:128000,contextSource:'acp'}));
  assert.equal(validAgentModelOverview({...ref,source:'acp'}),false);
 }
});

test('saved Rules display only in native owner channel; no guessed empty or edit authority',()=>{
 const s=snapshot();s.capabilities=Object.fromEntries(Object.keys(s.capabilities).map(k=>[k,false]));delete s.profiles;delete s.resources;delete s.workspacePolicy;delete s.scope;
 assert.ok(decodeAgentSettings(s,false));
 s.ownerRules=[{level:'global',savedRevision:'0',rules:[]},{level:'research',savedRevision:'3',title:'Research A',rules:['Keep relative workspace paths.']},{level:'task',savedRevision:'1',title:'Selected task',rules:['Rule 1\nRule 2']}];
 assert.ok(decodeAgentSettings(s,true));assert.equal(decodeAgentSettings(s,false),undefined);
 for(const layers of [[{...s.ownerRules[0],rules:['False absent']}],[{...s.ownerRules[2],rules:['a'.repeat(1025)]}],[{...s.ownerRules[1],ownerSession:'private'}],[s.ownerRules[0],s.ownerRules[0]]])assert.equal(decodeAgentSettings({...s,ownerRules:layers},true),undefined);
});
