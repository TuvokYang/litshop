// Owned synthetic ACP agent using official stable v1 SDK bindings.
// No model/provider network requests, credentials, user files or tools.
import * as acp from '@agentclientprotocol/sdk';
import assert from 'node:assert/strict';
import { Readable, Writable } from 'node:stream';
import { randomUUID } from 'node:crypto';
import { dirname, isAbsolute, join } from 'node:path';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';

const stateDir = process.argv[2];
assert(isAbsolute(stateDir));
const methods = acp.methods;
const active = new Map();
const pending = new Map();
let initialized = false;
let auth = false;
const requireAuth = process.argv.includes('--fixture-auth');
const options = (choice='local-small',safe=true) => [
  {id:'model',name:'Synthetic model',type:'select',currentValue:choice,
   options:[{name:'Small',value:'local-small'},{name:'Large',value:'local-large'}]},
  {id:'safe',name:'Synthetic safe mode',type:'boolean',currentValue:safe},
];
const statePath = id => {
  assert.match(id,/^[0-9a-f-]{36}$/);
  return join(stateDir,id+'.json');
};
function save(record){
  writeFileSync(statePath(record.id),JSON.stringify(record),{mode:0o600});
}
function stored(id,cwd){
  if(!existsSync(statePath(id))) throw new acp.RequestError(-32002,'Synthetic session not found',{sessionId:id});
  const record=JSON.parse(readFileSync(statePath(id),'utf8'));
  // ACP v1 requires matching cwd for load/resume of the same session.
  if(record.cwd!==cwd) throw acp.RequestError.invalidParams(undefined,'Original session cwd does not match');
  return record;
}
function gated(){
  assert(initialized);
  if(requireAuth && !auth) throw acp.RequestError.authRequired();
}
function checkCwd(cwd){
  assert(isAbsolute(cwd));
  assert.equal(cwd,process.cwd());
}
function applyChoices(record,choices=[]){
  for(const c of choices??[]){
    if(c.configId==='model'){assert.equal(typeof c.value,'string');assert(['local-small','local-large'].includes(c.value));record.model=c.value;}
    else if(c.configId==='safe'){assert.equal(c.type,'boolean');assert.equal(typeof c.value,'boolean');record.safe=c.value;}
    else assert.fail('Unknown choice');
  }
}
const update = (ctx,id,update) => ctx.client.notify(methods.client.session.update,{sessionId:id,update});
const text = (ctx,id,kind,text) => update(ctx,id,{sessionUpdate:kind,content:{type:'text',text}});
const app = acp.agent({name:'lit-owned-sdk-fixture'})
 .onRequest(methods.agent.initialize,({params})=>{
   assert.equal(params.protocolVersion,acp.PROTOCOL_VERSION);
   assert.equal(params.clientInfo.name,'litshop');
   // SDK parsed typed schema: host must not advertise file/terminal access.
   assert(!params.clientCapabilities?.fs?.readTextFile);
   assert(!params.clientCapabilities?.fs?.writeTextFile);
   assert(!params.clientCapabilities?.terminal);
   assert(params.clientCapabilities?.session?.configOptions?.boolean);
   initialized=true;
   return {protocolVersion:acp.PROTOCOL_VERSION,agentInfo:{name:'lit-owned-sdk-fixture',version:'1.0.0'},agentCapabilities:{loadSession:true,sessionCapabilities:{options:{},resume:{},close:{},list:{}}},authMethods:requireAuth?[{id:'fixture-consent',name:'Synthetic local login'}]:[]};
 })
 .onRequest(methods.agent.authenticate,({params})=>{
   assert(requireAuth);assert.equal(params.methodId,'fixture-consent');auth=true;return {};
 })
 .onRequest(methods.agent.session.options,({params})=>{
   gated();checkCwd(params.cwd);
   const s=params.sessionId?stored(params.sessionId,params.cwd):{model:'local-small',safe:true};
   return {configOptions:options(s.model,s.safe)};
 })
 .onRequest(methods.agent.session.new,({params})=>{
   gated();checkCwd(params.cwd);assert.deepEqual(params.mcpServers,[]);
   assert(!params.additionalDirectories?.length);
   const record={id:randomUUID(),cwd:params.cwd,model:'local-small',safe:true,turns:[]};
   applyChoices(record,params.configOptions);
   active.set(record.id,record);save(record);
   return {sessionId:record.id,configOptions:options(record.model,record.safe)};
 })
 .onRequest(methods.agent.session.setConfigOption,({params})=>{
   gated();const record=active.get(params.sessionId);assert(record);
   applyChoices(record,[params]);save(record);
   return {configOptions:options(record.model,record.safe)};
 })
 .onRequest(methods.agent.session.prompt,async ctx=>{
   gated();const {sessionId,prompt}=ctx.params;
   const record=active.get(sessionId);assert(record);
   assert(prompt.every(part=>part.type==='text'));
   const message=prompt.map(p=>p.text).join('');
   assert(message.length>0);record.turns.push(message);save(record);
   // The user cannot grant this fixture any real access. Verify host returns a denial.
   const denied=await ctx.client.request(methods.client.session.requestPermission,{
     sessionId,toolCall:{toolCallId:'fixture-denied',title:'No actual tool',rawInput:{secret:'DO_NOT_SHOW_RAW'}},
     options:[{optionId:'allow',name:'Allow',kind:'allow_once'},{optionId:'deny',name:'Deny',kind:'reject_once'}]
   });
   assert.deepEqual(denied.outcome,{outcome:'selected',optionId:'deny'});
   await update(ctx,sessionId,{sessionUpdate:'tool_call',toolCallId:'fixture-denied',title:'Synthetic denied test',kind:'read',status:'failed',rawInput:{secret:'DO_NOT_SHOW_RAW'}});
   await text(ctx,sessionId,'agent_thought_chunk','DO_NOT_SHOW_THOUGHT');
   await text(ctx,randomUUID(),'agent_message_chunk','DO_NOT_SHOW_FOREIGN');
   if(message.startsWith('WAIT ')){
     // Install cancellation handler before publishing first chunk so Rust can
     // cancel deterministically upon seeing the streamed prefix.
     const wait=new Promise(resolve=>pending.set(sessionId,resolve));
     await text(ctx,sessionId,'agent_message_chunk','waiting:'+message);
     await wait;
     pending.delete(sessionId);
     await text(ctx,sessionId,'agent_message_chunk','DO_NOT_SHOW_LATE_CANCEL');
     return {stopReason:'cancelled'};
   }
   await text(ctx,sessionId,'agent_message_chunk','sdk:');
   await text(ctx,sessionId,'agent_message_chunk',message);
   return {stopReason:'end_turn'};
 })
 .onNotification(methods.agent.session.cancel,({params})=>{
   const resolve=pending.get(params.sessionId);
   if(resolve) resolve();
 })
 .onRequest(methods.agent.session.load,async ctx=>{
   gated();const {sessionId,cwd,mcpServers,configOptions}=ctx.params;
   checkCwd(cwd);assert.deepEqual(mcpServers,[]);
   const record=stored(sessionId,cwd);
   applyChoices(record,configOptions);active.set(sessionId,record);save(record);
   for(const message of record.turns) await text(ctx,sessionId,'user_message_chunk',message);
   await text(ctx,sessionId,'agent_message_chunk','sdk explicit replay');
   return {configOptions:options(record.model,record.safe)};
 })
 .onRequest(methods.agent.session.resume,({params})=>{
   gated();checkCwd(params.cwd);assert.deepEqual(params.mcpServers??[],[]);
   const record=stored(params.sessionId,params.cwd);
   applyChoices(record,params.configOptions);active.set(record.id,record);save(record);
   // ACP resume must not replay history.
   return {configOptions:options(record.model,record.safe)};
 })
 .onRequest(methods.agent.session.close,({params})=>{
   gated();assert(active.delete(params.sessionId));
   return {};
 });
const conn=app.connect(acp.ndJsonStream(Writable.toWeb(process.stdout),Readable.toWeb(process.stdin)));
await conn.closed;
