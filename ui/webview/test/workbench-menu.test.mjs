import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {WorkbenchMenuDispatcher,nativeDesktopMenuOperation,decodeNativeWorkbenchMenuCapability,matchNativeWorkbenchMenuIntent} from '../dist/workbench-menu.js';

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
