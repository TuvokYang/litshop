import test from 'node:test';import assert from 'node:assert/strict';
import {boardHistoryRows} from '../dist/research-task-history.js';
const t=(id,status,createdMs,endedMs)=>({id:'task:'+id,title:id,task:{id,title:id,status,todoCounts:{done:0,total:0},times:{createdMs,endedMs},actualAgent:{name:'Verified actor',role:'researcher'}}});
test('history orders verified creation times newest first, retains terminal tasks, no guessed time or role',()=>{
 const nodes=[t('old','completed',1000,2000),t('unknown','pending',undefined),t('new','invalidated',4000,5000),{id:'coordinator:main',title:'Coordinator',coordinator:{conversationId:'main',phase:'closed'}}];
 const rows=boardHistoryRows(nodes);assert.deepEqual(rows.map(r=>r.id),['new','old','unknown','main']);assert.equal(rows[0].createdMs,4000);assert.equal(rows[0].endedMs,5000);assert.equal(rows[0].role,'researcher');assert.equal(rows[0].status,'invalidated');assert.equal(rows[2].createdMs,undefined);assert.equal(rows[3].createdMs,undefined);assert.equal(rows[3].status,'closed');assert.equal(rows[3].kind,'coordinator');
});

// A tiny DOM stand-in exercises actual component identity/reconciliation in
// node; real pointer and focus behavior is additionally covered in the browser
// harness. It intentionally models detachment causing focus loss.
class ElementStub {
 constructor(doc){this.doc=doc;this.nodes=[];this.scrollTop=0;this.disabled=false}
 get children(){return {item:i=>this.nodes[i]??null}}
 append(...nodes){for(const n of nodes)this.insertBefore(n,null)}
 insertBefore(n,at){n.remove();const i=at===null?this.nodes.length:this.nodes.indexOf(at);assert.ok(i>=0);this.nodes.splice(i,0,n);n.parent=this}
 replaceChildren(...nodes){for(const n of [...this.nodes])n.remove();this.append(...nodes)}
 remove(){if(!this.parent)return;const p=this.parent;p.nodes.splice(p.nodes.indexOf(this),1);this.parent=undefined;if(this.doc.activeElement===this)this.doc.activeElement=null}
 setAttribute(){}
 focus(){this.doc.activeElement=this}
 click(){if(!this.disabled)this.onclick?.()}
}
test('history polling keeps existing row identity/focus, refreshes real state and rejects removed or disabled rows',async()=>{
 const {ResearchTaskHistory}=await import('../dist/research-task-history.js');
 const doc={activeElement:null,createElement:()=>new ElementStub(doc)},selected=[];
 const h=new ResearchTaskHistory(doc,()=> 'zh-CN',(id,kind)=>selected.push([id,kind]));
 const view={nodes:[t('a','running',2000),t('b','pending',1000)],canSelectTask:true};
 h.update(view);const list=h.root.nodes[1],a=list.nodes[0],b=list.nodes[1],oldChildren=a.nodes.slice();a.focus();list.scrollTop=12;
 h.update({...view});assert.equal(list.nodes[0],a);assert.deepEqual(a.nodes,oldChildren);assert.equal(doc.activeElement,a);assert.equal(list.scrollTop,12);
 h.update({...view,nodes:[t('a','completed',2000,3000),t('b','pending',1000),t('c','pending',4000)]});
 assert.deepEqual(list.nodes.slice(1),[a,b]);assert.equal(doc.activeElement,a);assert.ok(a.title.includes('完成'));a.click();assert.deepEqual(selected,[['a','task']]);
 h.update({...view,canSelectTask:false});a.click();assert.equal(selected.length,1);
 h.update({...view,nodes:[t('b','running',1000)]});assert.equal(list.nodes[0],b);assert.equal(list.nodes.length,1);a.onclick();assert.equal(selected.length,1);b.click();assert.deepEqual(selected,[['a','task'],['b','task']]);
});
