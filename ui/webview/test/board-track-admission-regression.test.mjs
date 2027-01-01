/** Controlled DOM/track adapter, not the application data source. This isolates
 * the shell's durable admission boundary; a separate real browser verifies geometry. */
import test from 'node:test';import assert from 'node:assert/strict';
import {ResearchBoardShell} from '../dist/research-board-shell.js';
const P='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const row=(id,text=id)=>({id,taskId:'',timeMs:1700000000000,text});
function fixture(){
 const doc={};class Element{constructor(){this.ownerDocument=doc;this.attributes=new Map;this.clientHeight=600;this.hidden=false;this.style={setProperty(){}}}append(){}replaceChildren(){}remove(){}setAttribute(k,v){this.attributes.set(k,v)}removeAttribute(k){this.attributes.delete(k)}hasAttribute(k){return this.attributes.has(k)}getBoundingClientRect(){return {height:32}}}
 doc.createElement=()=>new Element;const timers=new Map;let next=0;doc.defaultView={performance:{now:()=>0},matchMedia:()=>({matches:true}),requestAnimationFrame:cb=>{const id=++next;timers.set(id,setImmediate(()=>{timers.delete(id);cb(1000)}));return id},cancelAnimationFrame:id=>{clearImmediate(timers.get(id));timers.delete(id)}};
 const old=globalThis.ResizeObserver;globalThis.ResizeObserver=class{observe(){}disconnect(){}};
 const state={allow:true,baselineCalls:[],appendCalls:[]};const track={setBaseline(records){state.baselineCalls.push(records.map(r=>r.id));return state.allow},append(record,key){state.appendCalls.push([record.id,key]);return state.allow},dispose(){}};
 const root=new Element,projection={projectId:P,generation:'1',revision:1,title:'Synthetic admission fixture',nodes:[],edges:[],partial:false,canSelectTask:false};
 const shell=new ResearchBoardShell(root,projection,()=>({update(){},dispose(){}}),()=>track,()=>{});return {shell,state,dispose(){shell.dispose();if(old===undefined)delete globalThis.ResizeObserver;else globalThis.ResizeObserver=old}};
}
test('track-rejected event is not admitted or poisoned: exact retry reaches track',async()=>{
 const f=fixture();try{const {shell,state}=f;assert.equal(await shell.baseline([row('one')]),true);state.allow=false;assert.equal(await shell.append(row('two'),'two'),false);assert.deepEqual(state.appendCalls,[['two','two']]);state.allow=true;assert.equal(await shell.append(row('two'),'two'),true);assert.deepEqual(state.appendCalls,[['two','two'],['two','two']]);const count=state.appendCalls.length;assert.equal(await shell.append(row('two'),'two'),true,'exact accepted replay is idempotent');assert.equal(state.appendCalls.length,count);assert.equal(await shell.append(row('two','changed immutable presentation'),'two'),false,'same event ID conflicting receipt cannot become accepted');assert.equal(state.appendCalls.length,count);}finally{f.dispose()}
});
test('failed retained baseline reports failure: same exact baseline and next event may be safely retried',async()=>{
 const f=fixture();try{const {shell,state}=f;state.allow=false;assert.equal(await shell.baseline([row('one')]),false);assert.equal(shell.track.hidden,true,'rejected first baseline must not leave permanent empty reserved track');state.allow=true;assert.equal(await shell.baseline([row('one')]),true);assert.deepEqual(state.baselineCalls,[['one'],['one']]);assert.equal(await shell.append(row('one'),'one'),true,'baseline admission prevents duplicate appearance');assert.equal(state.appendCalls.length,0);assert.equal(await shell.append(row('two'),'two'),true);assert.equal(await shell.append(row('bad'),'wrong'),false);assert.deepEqual(state.appendCalls,[['two','two']]);}finally{f.dispose()}
});

test('recovery baseline cannot overwrite a conflicting already admitted exact receipt',async()=>{
 const f=fixture();try{const {shell,state}=f;const accepted={...row('one','old current label'),receiptFingerprint:'durable-key-A'};assert.equal(await shell.baseline([accepted]),true);assert.equal(await shell.baseline([{...accepted,text:'new current label'}]),true,'current label may change without changing the receipt');assert.equal(await shell.baseline([{...accepted,receiptFingerprint:'changed durable target'}]),false,'same receipt ID must not overwrite already accepted source evidence');assert.equal(state.baselineCalls.length,2);assert.equal(await shell.append(accepted,'one'),true);}finally{f.dispose()}
});
