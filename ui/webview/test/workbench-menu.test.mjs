import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {WorkbenchMenuDispatcher,NativeWorkbenchMenuTransport,connectNativeWorkbenchMenu,nativeDesktopMenuOperation,decodeNativeWorkbenchMenuCapability,matchNativeWorkbenchMenuIntent} from '../dist/workbench-menu.js';

const binding='1'.repeat(64);
const cap=(actions,revision=1,token=binding)=>({version:1,binding:token,revision,actions});
const locals=log=>({'show-library':()=>log.push('show-library'),'show-research':()=>log.push('show-research'),'toggle-inspector':()=>log.push('toggle-inspector'),'agent-settings':()=>log.push('agent-settings')});
const rows=view=>view.sections.flatMap(s=>s.groups.flat());
const available=view=>rows(view).filter(r=>r.enabled).map(r=>r.action);
const intent=(action,revision=1,requestId=1)=>({version:1,type:'workbench.menu.intent',binding,revision,requestId,action});

test('canonical menu mirrors native order, logical groups and both full locale labels',()=>{
 const native=readFileSync(new URL('../../../crates/litshop-gui/src/desktop_ui.rs',import.meta.url),'utf8');
 const source=native.slice(native.indexOf('fn native_menu_catalog'),native.indexOf('fn native_menu_sections'));
 const owner=readFileSync(new URL('../../../crates/litshop-gui/src/workbench_menu_owner.rs',import.meta.url),'utf8');
 const actionEnum=owner.slice(owner.indexOf('enum DesktopMenuAction'),owner.indexOf('const MAX_JS_INTEGER'));
 const nativeIds=new Map(Array.from(actionEnum.matchAll(/([A-Za-z]+)=(\d+),/g),m=>[m[1],Number(m[2])]));
 assert.ok(source.includes('if can_reopen'));
 const fullKeys=[
 ['text.file',[['text.new-literature-item','text.import-literature-package','text.import-from-zotero','text.export-literature-package'],['open-library'],['reader.text.open','reopen-library']]],
 ['text.edit',[['text.find','text.advanced-search','text.batch-edit','duplicate.finder']]],
 ['text.view',[['text.library'],['text.toggle-inspector','text.more-default-columns','text.toggle-reader-navigation']]],
 ['text.tools',[['text.library-configuration','text.sync-and-backup','text.plugins','text.citations','acquisition.open'],['workspace.research','agent.config'],['text.settings']]],
 ['text.help',[['text.about-litshop']]],
 ];
 const groups=[[ [0,1,3,2],[20],[28,27] ],[[5,6,7,25]],[[9],[10,11,12]],[[4,13,15,17,18],[22,19],[8]],[[21]]];
 // Verify the current Rust source operation mapping, not only hard-coded labels.
 const nativeRows=Array.from(source.matchAll(/\("([^"]+)",Some\(A::([A-Za-z]+)\)\)/g),m=>[m[1],nativeIds.get(m[2]),m[2].replace(/[A-Z]/g,(x,i)=>(i?'-':'')+x.toLowerCase())]);
 assert.deepEqual(nativeRows.map(([key,id])=>[key,id]),fullKeys.flatMap(([,g],i)=>g.flatMap((row,j)=>row.map((k,n)=>[k,groups[i][j][n]]))));
 const d=new WorkbenchMenuDispatcher(locals([]),{capability:()=>cap(['reopen-library']),dispatch:()=>assert.fail('render must not dispatch')});
 for(const locale of ['zh-CN','en-US']){
  const labels=JSON.parse(readFileSync(new URL('../../../crates/litshop-gui/i18n/'+locale+'.json',import.meta.url),'utf8'));
  const view=d.present(locale,'library');
  assert.deepEqual(view.sections.map(s=>s.label),fullKeys.map(([key])=>labels[key].full));
  assert.deepEqual(view.sections.map(s=>s.groups.map(g=>g.map(r=>r.label))),fullKeys.map(([,g])=>g.map(row=>row.map(key=>labels[key].full))));
  assert.deepEqual(view.sections.map(s=>s.groups.map(g=>g.map(r=>nativeDesktopMenuOperation(r.action)))),groups);
  assert.deepEqual(rows(view).map(r=>r.action),nativeRows.map(row=>row[2]));
 }
});

test('HTTP preview keeps only existing local actions and no reopen condition',()=>{
 const log=[],d=new WorkbenchMenuDispatcher(locals(log));
 assert.deepEqual(available(d.present('zh-CN','library')),['show-library','toggle-inspector','show-research','agent-settings']);
 assert.deepEqual(available(d.present('zh-CN','research')),['show-library','show-research','agent-settings']);
 assert(!rows(d.present('zh-CN','library')).some(r=>r.action==='reopen-library'));
 for(const a of rows(d.present('zh-CN','library')).map(r=>r.action)){
  const v=d.present('zh-CN','library'),expected=['show-library','toggle-inspector','show-research','agent-settings'].includes(a);
  assert.equal(d.dispatch(v,a),expected,a);
 }
 assert.deepEqual(log,['show-library','toggle-inspector','show-research','agent-settings']);
 const old=d.present('zh-CN','library'),fresh=d.present('zh-CN','research');
 assert.equal(d.dispatch(old,'toggle-inspector'),false);
 assert.equal(d.dispatch(fresh,'toggle-inspector'),false);
 assert.equal(d.dispatch(fresh,'show-research'),true);
 assert.equal(d.dispatch(fresh,'show-research'),false);
 assert.equal(d.dispatch({...fresh},'show-research'),false);
 assert.equal(d.dispatch(d.present('zh-CN','library'),'/tmp/file'),false);
});

test('native owner presentation only admits exact offered action; stale or unavailable never falls back',()=>{
 let current=cap(['open-library-folder','show-library']);const log=[],requests=[];
 const d=new WorkbenchMenuDispatcher(locals(log),{capability:()=>current,dispatch:v=>requests.push(v)});
 const view=d.present('zh-CN','research');
 assert.deepEqual(available(view),['open-library-folder','show-library']);
 assert.equal(d.dispatch(view,'settings'),false);
 assert.equal(d.dispatch(view,'open-library-folder'),true);
 assert.deepEqual(requests,[intent('open-library-folder')]);assert.deepEqual(log,[]);
 assert.equal(d.dispatch(view,'open-library-folder'),false);
 const stale=d.present('zh-CN','research');current=cap(['open-library-folder'],2);
 assert.equal(d.dispatch(stale,'open-library-folder'),false);
 const changed=d.present('zh-CN','research');current=cap(['open-library-folder','reopen-library'],2);
 assert.equal(d.dispatch(changed,'open-library-folder'),false);
 const rebound=d.present('zh-CN','research');current=cap(['open-library-folder','reopen-library'],2,'2'.repeat(64));
 assert.equal(d.dispatch(rebound,'open-library-folder'),false);
 const fresh=d.present('zh-CN','research');
 assert.equal(d.dispatch(fresh,'reopen-library'),true);assert.equal(requests.length,2);
 assert.equal(requests[1].requestId,2);assert.equal(requests[1].binding,'2'.repeat(64));
 current={...current,approved:true};
 const unavailable=d.present('zh-CN','library');
 assert.deepEqual(available(unavailable),[]);
 assert.equal(d.dispatch(unavailable,'show-library'),false);
 assert.deepEqual(log,[]);assert.equal(requests.length,2);
});

test('native menu messages are closed, scoped and only requests to existing handler',()=>{
 const held=decodeNativeWorkbenchMenuCapability(cap(['find','open-library-folder']));
 assert.deepEqual(held.actions,['open-library-folder','find']);
 assert.deepEqual(matchNativeWorkbenchMenuIntent(intent('find'),held),intent('find'));
 for(const bad of [
  {...intent('find'),revision:2},{...intent('find'),binding:'2'.repeat(64)},
  {...intent('find'),requestId:0},{...intent('find'),requestId:1.5},
  {...intent('find'),action:'settings'},{...intent('find'),action:'exec'},
  {...intent('find'),path:'/private'},{...intent('find'),approved:true},
  {...intent('find'),method:'mutate'},{...intent('find'),body:{path:'/private'}},
 ])assert.equal(matchNativeWorkbenchMenuIntent(bad,held),undefined);
 for(const bad of [
  cap(['find','find']),cap(['arbitrary-command']),cap(['find'],0),cap(['find'],1,'0'.repeat(64)),
  {...cap(['find']),canWrite:true},{...cap(['find']),actions:{find:true}},
 ])assert.equal(decodeNativeWorkbenchMenuCapability(bad),undefined);
 let n=0;
 const d=new WorkbenchMenuDispatcher(locals([]),{capability:()=>cap(['find']),dispatch:()=>{n++;throw Error('outcome unknown')}});
 const view=d.present('en-US','library');
 assert.equal(d.dispatch(view,'find'),false);
 assert.equal(d.dispatch(view,'find'),false);assert.equal(n,1);
});

test('canonical native read shell retains local navigation but does not invent native settings',()=>{
 const log=[];
 const missing=new WorkbenchMenuDispatcher(locals(log),undefined,true);
 const before=missing.present('zh-CN','library');
 assert.deepEqual(available(before),['show-library','toggle-inspector','show-research']);
 assert.equal(missing.dispatch(before,'agent-settings'),false);
 assert.equal(missing.dispatch(before,'show-research'),true);
 assert.deepEqual(log,['show-research']);
 const sent=[];
 const real=new WorkbenchMenuDispatcher(locals(log),{capability:()=>cap(['agent-settings']),dispatch:v=>sent.push(v)},true);
 const view=real.present('zh-CN','research');
 assert.deepEqual(available(view),['show-library','show-research','agent-settings']);
 assert.equal(real.dispatch(view,'agent-settings'),true);
 assert.deepEqual(sent,[intent('agent-settings')]); // no preview settings fallback.
 assert.deepEqual(log,['show-research']);
});

test('private native WebView2 menu transport consumes exact actual capability, never retries concealed action',()=>{
 let receive,changed=0;const sent=[];
 const port={postMessage:x=>sent.push(x),addEventListener:(kind,f)=>{assert.equal(kind,'message');receive=f;},removeEventListener:(kind,f)=>{assert.equal(kind,'message');assert.equal(f,receive);receive=undefined;}};
 const transport=new NativeWorkbenchMenuTransport(port,()=>changed++);
 const message=capability=>receive?.({data:{version:1,type:'workbench.menu.capability',capability}});
 const d=new WorkbenchMenuDispatcher(locals([]),transport,true);
 transport.request();
 assert.deepEqual(sent,[{version:1,type:'workbench.menu.read'}]);
 assert(!available(d.present('zh-CN','library')).includes('agent-settings'));
 message(cap(['agent-settings'],1));
 assert(available(d.present('zh-CN','library')).includes('agent-settings'));
 const view=d.present('zh-CN','library');
 assert.equal(d.dispatch(view,'agent-settings'),true);
 assert.deepEqual(sent[1],intent('agent-settings'));
 assert.equal(transport.capability(),undefined);
 assert.equal(d.dispatch(view,'agent-settings'),false);
 // A native modal may have concealed the surface and no outcome arrives.
 // A fresh explicit menu-open can request a new actual projection, never
 // retry that intent or accept a replay of the old capability revision.
 transport.request();message(cap(['agent-settings'],1));
 assert.equal(transport.capability(),undefined);
 transport.request();message(cap(['agent-settings'],2));
 assert.equal(transport.capability().revision,2);
 receive({data:{version:1,type:'workbench.menu.result',binding,revision:1,requestId:1,outcome:'handler-returned'}});
 assert.equal(transport.capability().revision,2);
 transport.request();message(cap(['about'],1,'2'.repeat(64)));
 assert.equal(transport.capability().binding,'2'.repeat(64));
 transport.request();message(cap(['agent-settings'],3,binding));
 assert.equal(transport.capability(),undefined);
 assert.equal(sent.filter(x=>x.type==='workbench.menu.intent').length,1);
 const win={chrome:{webview:port}};win.top=win;
 assert.equal(connectNativeWorkbenchMenu(win,{URL:'http://127.0.0.1:4173/browser.html'},()=>{}),undefined);
 assert.equal(connectNativeWorkbenchMenu({...win,top:{}},{URL:'https://litshop.localhost/browser.html'},()=>{}),undefined);
 transport.dispose();assert.equal(receive,undefined);assert(changed>0);
});

test('canonical native read settings consumes its local view; actual editor remains original separately offered action',()=>{
 let settingsRead=true,current;const requests=[],log=[];
 const d=new WorkbenchMenuDispatcher(locals(log),{capability:()=>current,dispatch:v=>requests.push(v)},true,()=>settingsRead);
 const readView=d.present('zh-CN','library');
 assert(available(readView).includes('agent-settings'));
 assert(d.consumeNativeSettingsRead(readView));assert(!d.consumeNativeSettingsRead(readView));
 assert(!d.dispatch(readView,'agent-settings'));assert.deepEqual(requests,[]);assert.deepEqual(log,[]);
 // Actual physical menu has now provided a fresh editor capability. The
 // explicit editor request is the original action, never a local fake form.
 current=cap(['agent-settings'],2);
 const editView=d.present('zh-CN','library');assert.equal(d.dispatch(editView,'agent-settings'),true);
 assert.deepEqual(requests,[intent('agent-settings',2,1)]);assert.deepEqual(log,[]);
 assert.equal(d.dispatch(editView,'agent-settings'),false);
 settingsRead=false;current=cap(['agent-settings'],3);
 const fallback=d.present('zh-CN','library');assert(!d.consumeNativeSettingsRead(fallback));
 assert(d.dispatch(fallback,'agent-settings'));assert.deepEqual(requests.at(-1),intent('agent-settings',3,2));
 current=undefined;
 const unavailable=d.present('zh-CN','library');assert(!available(unavailable).includes('agent-settings'));assert(!d.dispatch(unavailable,'agent-settings'));
 settingsRead=true;const stale=d.present('zh-CN','library');settingsRead=false;
 assert(!d.consumeNativeSettingsRead(stale));assert.equal(requests.length,2);
});

test('independent create is sidebar-only real capability using the same exact one-use menu request serial',()=>{
 const sent=[],log=[];let current=cap(['new-independent-chat','about'],1);
 const d=new WorkbenchMenuDispatcher(locals(log),{capability:()=>current,dispatch:v=>sent.push(v)},true);
 assert(!rows(d.present('zh-CN','research')).some(r=>r.action==='new-independent-chat'));
 assert.equal(d.presentIndependentCreate('library'),undefined);
 const side=d.presentIndependentCreate('research');assert(side);
 const stale=d.presentIndependentCreate('research');assert(stale);
 assert.equal(d.dispatchIndependentCreate(side),false);assert.equal(sent.length,0);
 const fresh=d.presentIndependentCreate('research');assert(d.dispatchIndependentCreate(fresh));
 assert.deepEqual(sent,[intent('new-independent-chat',1,1)]);assert(!d.dispatchIndependentCreate(fresh));
 current=cap(['about'],2);assert.equal(d.presentIndependentCreate('research'),undefined);
 assert(d.dispatch(d.present('zh-CN','research'),'about'));assert.deepEqual(sent.at(-1),intent('about',2,2));
 assert.deepEqual(log,[]);
 assert.equal(new WorkbenchMenuDispatcher(locals([]),{capability:()=>cap(['new-independent-chat']),dispatch(){}},false).presentIndependentCreate('research'),undefined);
});
test('native creation handler return is not settlement; exact private no-ID created event only observes actual catalog',()=>{
 let receive,changed=0,observed=0;
 const posts=[],port={postMessage:m=>posts.push(m),addEventListener:(_,f)=>receive=f,removeEventListener:()=>{receive=undefined}};
 const transport=new NativeWorkbenchMenuTransport(port,()=>changed++,()=>observed++);
 const d=new WorkbenchMenuDispatcher(locals([]),transport,true);
 transport.request();receive({data:{version:1,type:'workbench.menu.capability',capability:cap(['new-independent-chat'],1)}});
 const selection=d.presentIndependentCreate('research');assert(selection&&d.dispatchIndependentCreate(selection));assert.equal(posts.length,2);
 receive({data:{version:1,type:'workbench.menu.result',binding,revision:1,requestId:1,outcome:'handler-returned'}});
 assert.equal(observed,0);assert.equal(d.presentIndependentCreate('research'),undefined);
 receive({data:{version:1,type:'workbench.independent.created',chatId:'fabricated'}});assert.equal(observed,0);
 // A physical clear/return may forfeit the handler receipt. The actual
 // durable no-ID event can only request a read of the real catalog.
 receive({data:{version:1,type:'workbench.menu.clear'}});
 receive({data:{version:1,type:'workbench.independent.created'}});assert.equal(observed,1);
 assert.deepEqual(posts.filter(x=>x.type==='workbench.menu.intent'),[intent('new-independent-chat')]);
 assert.equal(d.presentIndependentCreate('research'),undefined);transport.dispose();assert(changed>0);
});
