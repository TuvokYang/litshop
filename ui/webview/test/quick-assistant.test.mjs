import {test} from 'node:test';
import assert from 'node:assert/strict';
import {decodeQuickAssistantIntent,decodeQuickAssistantSnapshot} from '../dist/quick-assistant-contract.js';
import {QuickAssistantController} from '../dist/quick-assistant-controller.js';
const binding='test-assistant-view-0001',thread='test-assistant-thread-01';
const base={version:1,type:'quickAssistant.snapshot',binding,thread,revision:1,phase:'ready',canSend:true,canStop:false,canNew:true,canReference:true,canAttach:true,messages:[]};
const snapshot=(revision,overrides={})=>({...base,revision,...overrides});
test('private assistant contract rejects unrelated data and impossible action states',()=>{
 assert.ok(decodeQuickAssistantSnapshot(base));
 for(const v of [
  {...base,workspace:'/tmp/user-workspace'}, {...base,providerId:'private-model'},
  {...base,messages:[{role:'tool',text:'raw output'}]},
  {...base,messages:[{role:'assistant',text:'hi',completion:true}]},
  {...base,phase:'running'}, {...base,canStop:true},
  {...base,context:{used:0,size:0}}, {...base,context:{used:-1,size:2000}},
  {...base,activeText:'not running'}, {...base,ack:{request:0,accepted:true}}
 ])assert.equal(decodeQuickAssistantSnapshot(v),undefined);
 assert.deepEqual(decodeQuickAssistantSnapshot({...base,context:{used:0,size:2000}}).context,{used:0,size:2000});
 const attach={version:1,type:'quickAssistant.intent',binding,thread,revision:1,request:1,operation:'attach'};
 assert.ok(decodeQuickAssistantIntent(attach));
 assert.equal(decodeQuickAssistantIntent({...attach,path:'/tmp/file'}),undefined);
 assert.equal(decodeQuickAssistantIntent({...attach,text:'path'}),undefined);
 assert.equal(decodeQuickAssistantIntent({...attach,operation:'send',text:''}),undefined);
});
test('local controller requires fresh exact host binding, tracks admission and never retries',()=>{
 const outgoing=[],c=new QuickAssistantController({binding,dispatch:i=>outgoing.push(i)});
 assert.equal(c.request('send'),false);
 assert.equal(c.apply({...base,binding:'other-assistant-view-01'}),false);
 assert.ok(c.apply(base));c.setDraft('First question');
 assert.ok(c.request('send'));assert.equal(c.request('send'),false);
 assert.deepEqual(outgoing,[{version:1,type:'quickAssistant.intent',binding,thread,revision:1,request:1,operation:'send',text:'First question'}]);
 assert.equal(c.apply({...base,ack:{request:1,accepted:true}}),false);
 assert.ok(c.apply(snapshot(2,{ack:{request:2,accepted:true}})));assert.equal(c.waiting,true);assert.equal(c.draft,'First question');
 assert.ok(c.apply(snapshot(3,{ack:{request:1,accepted:false}})));assert.equal(c.draft,'First question');
 assert.ok(c.request('send'));
 const running={phase:'running',canSend:false,canStop:true,canNew:false,canReference:false,canAttach:false,activeText:'Partial'};
 assert.ok(c.apply(snapshot(4,{...running,ack:{request:2,accepted:true}})));assert.equal(c.draft,'');assert.equal(c.can('send'),false);
 assert.ok(c.request('stop'));assert.equal(outgoing[2].operation,'stop');assert.equal(outgoing[2].revision,4);assert.equal(outgoing[2].thread,thread);
 assert.ok(c.apply(snapshot(5,{ack:{request:3,accepted:true}})));c.setDraft('Not transferred');
 assert.ok(c.request('new'));assert.ok(c.apply(snapshot(6,{thread:'test-assistant-thread-02',ack:{request:4,accepted:true}})));assert.equal(c.draft,'');
 assert.ok(c.request('reference'));assert.deepEqual(Object.keys(outgoing.at(-1)).sort(),['binding','operation','request','revision','thread','type','version'].sort());
 c.detach();assert.equal(c.apply(snapshot(8)),false);assert.equal(c.request('attach'),false);
 const uncertain=new QuickAssistantController({binding,dispatch(){throw Error('transport unknown')}});
 uncertain.apply(base);uncertain.setDraft('Do not replay');assert.equal(uncertain.request('send'),false);assert.equal(uncertain.waiting,true);assert.equal(uncertain.request('send'),false);
});
class DomNode{
 constructor(tag){this.tagName=tag;this.children=[];this.className='';this.attributes=new Map();this.style={setProperty:(k,v)=>this.style[k]=v};this.hidden=false;this.disabled=false;this.value='';this.textContent='';this.scrollTop=0;this.scrollHeight=0;this.clientHeight=0}
 append(...nodes){this.children.push(...nodes)}
 replaceChildren(...nodes){this.children=nodes}
 setAttribute(k,v){this.attributes.set(k,String(v))}
 getAttribute(k){return this.attributes.get(k)??null}
 querySelector(selector){return all(this).find(n=>selector.startsWith('.')?n.className.split(' ').includes(selector.slice(1)):n.tagName===selector)??null}
 click(){if(!this.disabled)this.onclick?.()}
}
const all=n=>n.children.flatMap(c=>[c,...all(c)]);
const label=(n,name)=>all(n).find(c=>c.getAttribute('aria-label')===name);
test('unmounted assistant view renders only host conversation and exact current actions',async()=>{
 const {QuickAssistantView}=await import('../dist/legacy-test/quick-assistant-view.js');
 const old=globalThis.document;globalThis.document={activeElement:null,createElement:t=>new DomNode(t)};
 try{
  const mount=new DomNode('main'),outgoing=[],view=new QuickAssistantView(mount,{binding,dispatch:i=>outgoing.push(i)});
  const root=mount.children[0];
  assert.equal(root.hidden,true);assert.equal(all(root).length,0);
  assert.ok(view.applyHostSnapshot(snapshot(1,{messages:[{role:'user',text:'Question'},{role:'assistant',text:'<script>not executable</script>'}]})));
  assert.equal(root.hidden,false);
  assert.equal(all(root).filter(n=>n.tagName==='article').length,2);
  assert.equal(label(root,'助手回复').textContent,'<script>not executable</script>');
  assert.equal(all(root).some(n=>n.tagName==='script'),false);
  assert.equal(label(root,'上下文 — / —').className,'qa-context');
  assert.equal(label(root,'发送').disabled,true);
  assert.deepEqual(root.querySelector('.qa-actions').children.slice(0,3).map(n=>n.getAttribute('aria-label')),['引用','添加附件','新对话']);
  assert.equal(label(root.querySelector('.qa-header'),'新对话'),undefined);
  assert.equal(label(root.querySelector('.qa-actions'),'发送'),undefined);
  assert.equal(label(root.querySelector('.qa-input-box'),'发送'),label(root,'发送'));
  assert.ok(root.querySelector('.qa-avatar').children[0].src.endsWith('/icons/quick-assistant.svg'));
  const input=root.querySelector('textarea');input.value='Ask';input.oninput();
  const oldSend=label(root,'发送');assert.equal(oldSend.disabled,false);
  assert.ok(view.applyHostSnapshot(snapshot(2,{context:{used:0,size:32768}})));
  oldSend.click();assert.equal(outgoing.length,0);
  label(root,'发送').click();assert.equal(outgoing[0].text,'Ask');assert.equal(outgoing[0].revision,2);
  assert.ok(view.applyHostSnapshot(snapshot(3,{phase:'running',canSend:false,canStop:true,canNew:false,canAttach:false,canReference:false,activeText:'Actual progress',ack:{request:1,accepted:true}})));
  assert.equal(label(root,'正在回复').textContent,'Actual progress');
  assert.equal(label(root,'新对话').disabled,true);assert.equal(label(root,'添加附件').disabled,true);
  assert.equal(label(root,'发送'),undefined);
  label(root,'暂停').click();assert.equal(outgoing[1].operation,'stop');
  assert.equal(all(root).some(n=>n.className.includes('completion')),false);
  view.detach();assert.equal(root.hidden,true);assert.equal(all(root).length,0);
 }finally{globalThis.document=old}
});

test('opening assistant accepts a local draft without permitting transport until ready',()=>{
 const out=[],c=new QuickAssistantController({binding,dispatch:i=>out.push(i)});
 assert.ok(c.apply(snapshot(1,{phase:'opening',canSend:false,canNew:false,canReference:false,canAttach:false})));
 assert.equal(c.canEdit,true);c.setDraft('在连接期间输入');
 assert.equal(c.request('send'),false);assert.equal(out.length,0);
 assert.ok(c.apply(snapshot(2)));assert.equal(c.draft,'在连接期间输入');
 assert.ok(c.request('send'));assert.equal(out[0].text,'在连接期间输入');
});
