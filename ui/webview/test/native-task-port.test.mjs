import {test} from 'node:test';
import assert from 'node:assert/strict';
import {NativeTaskController,decodeNativeTaskSnapshot,decodeNativeTaskReceipt,validNativeTaskInput} from '../dist/native-task-port.js';
const projectId='10000000-0000-4000-8000-000000000001',taskId='10000000-0000-4000-8000-000000000002',chatId='10000000-0000-4000-8000-000000000003';
const task={kind:'task',projectId,generation:'4',viewRevision:2,taskId,taskRevision:'7'};
const independent={kind:'independent',chatId,catalogRevision:'9'};
const snapshot=(selection=task,revision=12,kind='manual',rights={canSend:true,canStop:false,canClose:true})=>({version:1,type:'nativeOwner.snapshot',selection,projection:{revision,kind,canConnect:false,canReviewTask:false,canCancelTask:false,...rights}});
const tick=()=>new Promise(r=>setImmediate(r));

test('strict native task projection allows only actual live rights or review-only connection; no raw profile, paths, launch or scheduled inbox',()=>{
 assert.ok(decodeNativeTaskSnapshot(snapshot()));
 assert.ok(decodeNativeTaskSnapshot(snapshot(independent,13,'independent')));
 assert.ok(decodeNativeTaskSnapshot(snapshot(task,14,'running_task',{canSend:false,canStop:false,canClose:false})));
 for(const raw of [
  {...snapshot(),ownerCookie:'private'},
  {...snapshot(),selection:{...task,root:'/private'}},
  {...snapshot(),projection:{...snapshot().projection,profileId:'private'}},
  {...snapshot(),projection:{...snapshot().projection,canConnect:true}},
  snapshot(task,12,'running_task'),
  snapshot(independent,12,'manual'),
  snapshot(task,12,'manual',{canSend:true,canStop:true,canClose:true}),
  snapshot({...task,taskRevision:'18446744073709551616'}),
  snapshot({...task,viewRevision:9007199254740992}),
 ])assert.equal(decodeNativeTaskSnapshot(raw),undefined);
 assert.equal(decodeNativeTaskReceipt({revision:12,outcome:'requested',path:'/private'}),undefined);
 assert.deepEqual(decodeNativeTaskReceipt({revision:12,outcome:'review_opened'}),{revision:12,outcome:'review_opened'});
 assert.ok(validNativeTaskInput('实际输入 🚀','task'));
 assert.ok(!validNativeTaskInput('/newtask','task'));
 assert.ok(!validNativeTaskInput('x\u0000','task'));
 assert.ok(!validNativeTaskInput('汉'.repeat(11000),'independent'));
});
test('review-only connect is exact to actual manual/coordinator or held independent, exclusive, one-use and never admits a prompt',async()=>{
 const connect={canConnect:true,canSend:false,canStop:false,canClose:false};
 const main={kind:'coordinator',projectId,generation:'4',viewRevision:2,conversationId:taskId,mainRevision:'7'};
 assert.ok(decodeNativeTaskSnapshot(snapshot(task,12,'manual',connect)));
 assert.ok(decodeNativeTaskSnapshot(snapshot(main,12,'coordinator',connect)));
 assert.ok(decodeNativeTaskSnapshot(snapshot(independent,12,'independent',connect)));
 for(const [selection,kind] of [[task,'pending_task'],[task,'running_task']])
  assert.equal(decodeNativeTaskSnapshot(snapshot(selection,12,kind,connect)),undefined);
 for(const right of ['canSend','canStop','canClose'])
  {assert.equal(decodeNativeTaskSnapshot(snapshot(task,12,'manual',{...connect,[right]:true})),undefined);assert.equal(decodeNativeTaskSnapshot(snapshot(independent,12,'independent',{...connect,[right]:true})),undefined);}
 let resolveAction;const sent=[],selected=[];
 const c=new NativeTaskController({select:async i=>{selected.push(i)},action:i=>(sent.push(i),new Promise(r=>resolveAction=r))},()=>{});
 c.bind(task);assert(c.apply(snapshot(task,12,'manual',connect)));assert.equal(selected.length,0);
 const ui=c.ui();assert.equal(ui.canConnect,true);assert.equal(ui.canSend,false);
 ui.onDraft('retain owner draft');ui.onIntent('connect','unapproved text');assert.equal(sent.length,0);
 ui.onIntent('connect');ui.onIntent('connect');assert.deepEqual(sent,[{version:1,type:'nativeOwner.intent',revision:12,operation:'connect'}]);
 resolveAction({revision:12,outcome:'review_opened'});await tick();
 assert.equal(c.ui().draft,'retain owner draft');assert.equal(c.ui().canConnect,false);assert.equal(c.ui().canSend,false);
 assert(c.apply(snapshot(task,13,'manual',connect)));c.ui().onIntent('connect');resolveAction({revision:13,outcome:'prompt_admitted'});await tick();
 assert.match(c.ui().statusHint,/未确认/);assert.equal(c.ui().canSend,false);assert.equal(sent.length,2);
 c.invalidate();assert.equal(c.ui().canConnect,false);assert.equal(c.apply(snapshot(task,13,'manual',connect)),false);
});

test('read binding and owner snapshots never select or send; only explicit typed selection and exact once action',async()=>{
 const selected=[],sent=[];let resolveAction;
 const c=new NativeTaskController({select:async i=>(selected.push(i),snapshot()),action:i=>(sent.push(i),new Promise(r=>resolveAction=r))},()=>{});
 c.bind(task);assert.equal(selected.length,0);assert.equal(c.ui().canSend,false);
 assert.equal(await c.select(),true);assert.deepEqual(selected,[{version:1,type:'nativeOwner.select',selection:task}]);
 assert.equal(c.apply(snapshot({...task,taskRevision:'8'},13)),false);
 const ui=c.ui();ui.onDraft('Exact owner text');ui.onIntent('send','Exact owner text');ui.onIntent('send','Exact owner text');
 assert.deepEqual(sent,[{version:1,type:'nativeOwner.intent',revision:12,operation:'send',text:'Exact owner text'}]);
 assert.equal(c.ui().canSend,false);resolveAction({revision:12,outcome:'prompt_admitted'});await tick();
 assert.equal(c.ui().draft,'');assert.equal(c.ui().canSend,false);
 assert.equal(c.apply(snapshot(task,12)),true);assert.equal(c.ui().canSend,false);
 assert.equal(c.apply(snapshot(task,13,'manual',{canSend:false,canStop:true,canClose:true})),true);
 c.ui().onIntent('stop');assert.deepEqual(sent[1],{version:1,type:'nativeOwner.intent',revision:13,operation:'stop'});
 resolveAction({revision:13,outcome:'requested'});await tick();
 assert.equal(c.apply(snapshot(task,14)),true);c.ui().onIntent('close');assert.deepEqual(sent[2],{version:1,type:'nativeOwner.intent',revision:14,operation:'close'});
 resolveAction({revision:14,outcome:'requested'});await tick();assert.equal(c.ui().canClose,false);
});
test('uncertain receipt preserves exact draft; stale delayed action cannot clear a different actor or replay old revision',async()=>{
 let resolveAction;const sent=[];
 const c=new NativeTaskController({select:async()=>undefined,action:i=>(sent.push(i),new Promise(r=>resolveAction=r))},()=>{});
 c.bind(task);assert.ok(c.apply(snapshot()));const a=c.ui();a.onDraft('keep me');a.onIntent('send','keep me');
 resolveAction({revision:12,outcome:'unknown'});await tick();assert.equal(c.ui().draft,'keep me');assert.match(c.ui().statusHint,/未确认/);a.onIntent('send','keep me');assert.equal(sent.length,1);
 const next={...task,taskRevision:'8',viewRevision:3};c.bind(next);assert.equal(c.apply(snapshot(next,12)),false);assert.ok(c.apply(snapshot(next,13)));const b=c.ui();b.onIntent('send','first actor');
 c.bind(independent);assert.ok(c.apply(snapshot(independent,14,'independent')));
 c.ui().onDraft('different actor');assert.equal(c.ui().canSend,false);
 resolveAction({revision:13,outcome:'prompt_admitted'});await tick();
 assert.equal(c.ui().draft,'different actor');assert.equal(c.ui().canSend,true);
 b.onIntent('send','first actor');assert.equal(sent.length,2);
 c.bind(next);assert.equal(c.ui().draft,'');assert.equal(c.apply(snapshot(next,13)),false);
 const current=c.ui();c.invalidate();assert.equal(c.ui().canSend,false);assert.equal(c.apply(snapshot(next,13)),false);current.onIntent('send','stale');assert.equal(sent.length,2);
 c.dispose();assert.equal(c.ui(),undefined);
});

test('actual shared ResearchView and IndependentChatView use original shells and explicit injected owner actions only',async()=>{
 const {ResearchView}=await import('../dist/research-view.js');
 const {IndependentChatView}=await import('../dist/independent-chat-view.js');
 class Dom {
  constructor(tag){this.tagName=tag;this.children=[];this.className='';this.attributes=new Map();this.style={setProperty:(k,v)=>this.style[k]=v};this.dataset={};this.disabled=false;this.hidden=false;this.scrollHeight=72;this.scrollTop=0;this.clientHeight=0;this.value='';this.content=''}
  set textContent(v){this.content=v;this.children=[]}
  get textContent(){return this.content+this.children.map(n=>n.textContent??String(n)).join('')}
  get childElementCount(){return this.children.length}
  append(...nodes){this.children.push(...nodes)}
  prepend(...nodes){this.children.unshift(...nodes)}
  replaceChildren(...nodes){this.children=nodes}
  setAttribute(k,v){this.attributes.set(k,String(v))}
  getAttribute(k){return this.attributes.get(k)??null}
  querySelector(selector){return all(this).find(n=>selector.startsWith('.')?n.className.split(' ').includes(selector.slice(1)):n.tagName===selector)}
  click(){if(!this.disabled)this.onclick?.()}
  focus(){}
  setSelectionRange(){}
 }
 const all=n=>[...n.children,...n.children.flatMap(c=>c instanceof Dom?all(c):[])];
 const cls=(root,name)=>all(root).filter(n=>n.className?.split(' ').includes(name));
 const button=(root,label)=>all(root).find(n=>n.getAttribute?.('aria-label')===label);
 const oldDocument=globalThis.document,oldFrame=globalThis.requestAnimationFrame;
 globalThis.document={activeElement:null,defaultView:{navigator:{}},documentElement:{lang:'zh-CN'},createElement:t=>{const node=new Dom(t);node.ownerDocument=globalThis.document;return node}};
 globalThis.requestAnimationFrame=f=>{f();return 0};
 try{
  const root=document.createElement('main'),generic=[],selected=[],sent=[];
  const v=new ResearchView(root,{send:i=>generic.push(i)});
  const retained={...task,viewRevision:8};
  const row={projectId,taskId,revision:8,taskTitle:'Native task',status:'completed',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',projectGeneration:'4',taskRevision:'7',taskCounts:{done:1,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
  assert.equal(v.applyHostMessage({version:1,type:'research.snapshot',snapshot:row}),true);
  assert.equal(cls(root,'composer-shell').length,1);assert.equal(root.querySelector('textarea').readOnly,true);
  assert.equal(v.attachNativeTaskPort({select:async i=>(selected.push(i),snapshot(retained)),action:async i=>(sent.push(i),{revision:i.revision,outcome:i.operation==='connect'?'review_opened':i.operation==='send'?'prompt_admitted':'requested'})}),true);
  assert.equal(selected.length,0);assert.equal(root.querySelector('textarea').readOnly,true);
  assert.equal(await v.selectNativeTask(),true);assert.equal(selected.length,1);assert.equal(root.querySelector('textarea').readOnly,false);
  const input=root.querySelector('textarea');input.value='Actual owner text';input.oninput();
  assert.equal(cls(root,'composer-shell').length,1);assert.equal(cls(root,'context-unknown').length,1);
  button(root,'发送').click();await tick();
  assert.deepEqual(sent,[{version:1,type:'nativeOwner.intent',revision:12,operation:'send',text:'Actual owner text'}]);assert.equal(generic.length,0);
  assert.equal(root.querySelector('textarea').value,'');assert.equal(button(root,'发送').disabled,true);
  assert.ok(v.applyNativeTaskSnapshot(snapshot(retained,13,'manual',{canSend:false,canStop:true,canClose:true})));
  assert.equal(button(root,'暂停').disabled,false);button(root,'暂停').click();await tick();
  assert.equal(sent[1].operation,'stop');assert.equal(generic.length,0);
  assert.ok(v.applyNativeTaskSnapshot(snapshot(retained,14,'manual',{canConnect:true,canSend:false,canStop:false,canClose:false})));
  const connectAgent=button(root,'Agent');assert.equal(connectAgent.disabled,false);connectAgent.click();
  assert.equal(button(root,'连接 Agent').disabled,false);assert.equal(cls(root,'composer-shell').length,1);assert.equal(button(root,'发送').disabled,true);
  button(root,'连接 Agent').click();await tick();
  assert.deepEqual(sent[2],{version:1,type:'nativeOwner.intent',revision:14,operation:'connect'});assert.equal(button(root,'Agent').disabled,true);assert.equal(button(root,'发送').disabled,true);assert.equal(generic.length,0);
  v.detachNativeTaskPort();assert.equal(root.querySelector('textarea').readOnly,true);

  const mainRoot=document.createElement('main'),mainView=new ResearchView(mainRoot,{send:i=>generic.push(i)}),mainSent=[];
  const conversationId='10000000-0000-4000-8000-000000000004';
  const mainSelection={kind:'coordinator',projectId,generation:'4',viewRevision:11,conversationId,mainRevision:'10'};
  assert.ok(mainView.applyCoordinatorSnapshot({projectId,generation:'4',viewRevision:11,main:{conversationId,revision:'10',phase:'active',name:'Coordinator',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}}));
  mainView.attachNativeTaskPort({select:async()=>snapshot(mainSelection,19,'coordinator'),action:async i=>(mainSent.push(i),{revision:i.revision,outcome:i.operation==='connect'?'review_opened':'prompt_admitted'})});
  assert.ok(await mainView.selectNativeTask());
  const mainInput=mainRoot.querySelector('textarea');mainInput.value='Coordinator question';mainInput.oninput();
  button(mainRoot,'发送').click();await tick();
  assert.deepEqual(mainSent,[{version:1,type:'nativeOwner.intent',revision:19,operation:'send',text:'Coordinator question'}]);
  assert.equal(cls(mainRoot,'composer-shell').length,1);assert.equal(generic.length,0);
  assert(mainView.applyNativeTaskSnapshot(snapshot(mainSelection,20,'coordinator',{canConnect:true,canSend:false,canStop:false,canClose:false})));button(mainRoot,'Agent').click();button(mainRoot,'连接 Agent').click();await tick();assert.deepEqual(mainSent[1],{version:1,type:'nativeOwner.intent',revision:20,operation:'connect'});assert.equal(button(mainRoot,'发送').disabled,true);

  const independentRoot=document.createElement('main'),chat=new IndependentChatView(independentRoot,'zh-CN',{more(){},refresh(){}});
  const history={summary:{id:chatId,title:'Existing chat',revision:'9',messageCount:0,workspaceReady:true},messages:[],byteLength:0};
  chat.render(history);assert.equal(independentRoot.querySelector('textarea').disabled,true);
  const chatSent=[];chat.attachNativeTaskPort({select:async()=>snapshot(independent,21,'independent'),action:async i=>(chatSent.push(i),{revision:i.revision,outcome:i.operation==='connect'?'review_opened':'prompt_admitted'})});
  assert.equal(await chat.selectNativeTask(),true);
  const chatInput=independentRoot.querySelector('textarea');chatInput.value='Existing chat only';chatInput.oninput();button(independentRoot,'发送').click();await tick();
  assert.deepEqual(chatSent,[{version:1,type:'nativeOwner.intent',revision:21,operation:'send',text:'Existing chat only'}]);assert.equal(cls(independentRoot,'composer-shell').length,1);
  const disconnected=snapshot(independent,22,'independent',{canConnect:true,canSend:false,canStop:false,canClose:false});assert(chat.applyNativeTaskSnapshot(disconnected));
  assert.equal(button(independentRoot,'连接').disabled,false);assert.equal(cls(independentRoot,'composer-shell').length,1);assert.equal(button(independentRoot,'发送').disabled,true);
  const draft=independentRoot.querySelector('textarea');draft.value='private unsent draft';draft.oninput();
  button(independentRoot,'连接').click();await tick();
  assert.deepEqual(chatSent[1],{version:1,type:'nativeOwner.intent',revision:22,operation:'connect'});assert.equal(independentRoot.querySelector('textarea').value,'private unsent draft');
  assert.equal(button(independentRoot,'发送').disabled,true);assert.equal(generic.length,0);
  chat.detachNativeTaskPort();assert.equal(independentRoot.querySelector('textarea').disabled,true);
 }finally{globalThis.document=oldDocument;globalThis.requestAnimationFrame=oldFrame}
});
