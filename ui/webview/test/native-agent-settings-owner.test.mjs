import test from 'node:test';
import assert from 'node:assert/strict';
import {NativeAgentSettingsOwnerController,decodeNativeAgentSettingsOwnerSnapshot,NativeAgentSettingsReadOnlyController,decodeNativeAgentSettingsReadOnlySnapshot,mountNativeAgentSettingsFromReadHost,connectNativeAgentSettingsClear} from '../dist/native-agent-settings-owner.js';
import {BrowserReadHost} from '../dist/browser-host.js';
import {decodeAgentSettings} from '../dist/agent-settings-contract.js';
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

const mcp={name:'Research provider',kind:'outbound',state:'saved'};
test('device saved MCP presets are inert exact display rows; missing differs from genuine empty',()=>{
 const s=snapshot(7);
 const actual={...s,mcpPresets:[mcp,{...mcp}]}; // duplicate names are different real saved presets
 assert.deepEqual(decodeNativeAgentSettingsReadOnlySnapshot(actual),actual);
 assert.deepEqual(decodeNativeAgentSettingsReadOnlySnapshot({...s,mcpPresets:[]}).mcpPresets,[]);
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot(s).mcpPresets,undefined);
 assert.equal(decodeAgentSettings({...s,profiles:undefined,resources:undefined,ownerRules:undefined,mcpPresets:[]},false),undefined);
 for(const row of [{...mcp,id:'private'},{...mcp,enabled:true},{...mcp,endpoint:'https://example.com'},
  {...mcp,state:'connected'},{...mcp,kind:'inbound'},{...mcp,name:'x/y'},{...mcp,name:'C:\\private'},
  {...mcp,name:'\u202Ehidden'},{...mcp,name:' api-key '},{...mcp,name:'sk-fixture'},{...mcp,name:'文'.repeat(43)}])
  assert.equal(decodeNativeAgentSettingsReadOnlySnapshot({...s,mcpPresets:[row]}),undefined);
 assert.equal(decodeNativeAgentSettingsReadOnlySnapshot({...s,mcpPresets:Array(65).fill(mcp)}),undefined);
});
const baseCaps={version:1,readOnly:true,library:true,researchProgress:true};
const realSettings={...snapshot(1),viewId:'11111111-1111-4111-8111-111111111111',mcpPresets:[mcp]};
test('actual native BrowserReadHost requires current capability and uses only closed settings GET',async()=>{
 const calls=[];let nextCaps=baseCaps,nextSettings=realSettings;
 const fetcher=async(url,init)=>{
  calls.push({url,init});
  return Response.json(url.endsWith('/capabilities')?nextCaps:nextSettings);
 };
 const native=BrowserReadHost.nativeRead(fetcher);
 assert.equal(native.canReadAgentSettings(),false);
 await assert.rejects(native.agentSettings());assert.equal(calls.length,0);
 assert.equal((await native.capabilities()).agentSettingsRead,undefined);
 await assert.rejects(native.agentSettings());assert.equal(calls.length,1);
 nextCaps={...baseCaps,agentSettingsRead:true};
 const browser=new BrowserReadHost(fetcher);
 await assert.rejects(browser.capabilities());
 assert.equal(browser.canReadAgentSettings(),false);
 await assert.rejects(browser.agentSettings());
 assert.equal((await native.capabilities()).agentSettingsRead,true);
 assert(native.canReadAgentSettings());
 const before=calls.length;
 assert.deepEqual(await native.agentSettings(),realSettings);
 assert.equal(calls.length,before+1);
 const {url,init}=calls.at(-1);
 assert.equal(url,'/api/preview/agent/settings');assert.equal(init.method,'GET');assert.equal(init.body,undefined);
 assert.equal(init.headers['X-Litshop-Preview'],'1');assert.equal(init.credentials,'omit');assert.equal(init.cache,'no-store');assert.equal(init.redirect,'error');
 // Existing canonical modal opener must not issue even a read for an
 // untrusted synthetic DOM click or an already retired owner.
 const noReads=calls.length;
 assert.equal(mountNativeAgentSettingsFromReadHost({}, {}, native,{type:'click',isTrusted:false},new AbortController().signal),undefined);
 const owner=new AbortController();owner.abort();
 assert.equal(mountNativeAgentSettingsFromReadHost({}, {}, native,{type:'click',isTrusted:true},owner.signal),undefined);
 assert.equal(calls.length,noReads);
 for(const malformed of [{...realSettings,viewId:'arbitrary'},{...realSettings,scope:{projectId:'foreign',generation:1}},
  {...realSettings,capabilities:{...cap,editRoles:true}},{...realSettings,mcpPresets:[{...mcp,endpoint:'https://example.com'}]}]){
  nextSettings=malformed;await assert.rejects(native.agentSettings());
 }
 nextCaps={...baseCaps,agentSettingsRead:false};
 await assert.rejects(native.capabilities());assert.equal(native.canReadAgentSettings(),false);
 const rejected=calls.length;await assert.rejects(native.agentSettings());assert.equal(calls.length,rejected);
});
test('actual settings read is fenced by new capability epoch, abort, and owner retirement',async()=>{
 let held,reads=0;
 const host=BrowserReadHost.nativeRead(async(url)=>{
  if(url.endsWith('/capabilities'))return Response.json({...baseCaps,agentSettingsRead:true});
  reads++;return new Promise(resolve=>{held=resolve});
 });
 await host.capabilities();
 const old=host.agentSettings();assert.equal(reads,1);
 await host.capabilities();held(Response.json(realSettings));await assert.rejects(old,'new physical capability supersedes previous read');
 const c=new AbortController(),aborted=host.agentSettings(c.signal);assert.equal(reads,2);c.abort();
 held(Response.json(realSettings));await assert.rejects(aborted);
 const closing=host.agentSettings();assert.equal(reads,3);host.retireAgentSettingsRead();held(Response.json(realSettings));
 await assert.rejects(closing);assert.equal(host.canReadAgentSettings(),false);
 await assert.rejects(host.agentSettings());assert.equal(reads,3);
});

test('only actual private top-frame settings clear event retires; no task/reader reuse or automatic opening',()=>{
 let receive,cleared=0,removed=false;
 const port={addEventListener(type,fn){assert.equal(type,'message');receive=fn},removeEventListener(type,fn){assert.equal(type,'message');assert.equal(fn,receive);removed=true}};
 const win={chrome:{webview:port}};win.top=win;
 assert.equal(connectNativeAgentSettingsClear(win,{URL:'http://127.0.0.1/browser.html'},()=>{cleared++}),undefined);
 assert.equal(connectNativeAgentSettingsClear(win,{URL:'https://litshop.localhost/browser.html?other'},()=>{cleared++}),undefined);
 assert.equal(connectNativeAgentSettingsClear({top:win,chrome:win.chrome},{URL:'https://litshop.localhost/browser.html'},()=>{cleared++}),undefined);
 const release=connectNativeAgentSettingsClear(win,{URL:'https://litshop.localhost/browser.html'},()=>{cleared++});assert(release);
 for(const data of [{version:1,type:'workbench.task.clear'},{version:1,type:'workbench.reader.clear'},{version:1,type:'workbench.settings.ready'},
  {version:2,type:'workbench.settings.clear'},{version:1,type:'workbench.settings.clear',other:true}])receive({data});
 assert.equal(cleared,0);
 receive({data:{version:1,type:'workbench.settings.clear'}});assert.equal(cleared,1);
 release();assert(removed);receive({data:{version:1,type:'workbench.settings.clear'}});assert.equal(cleared,1);
});
