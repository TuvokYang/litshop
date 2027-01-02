import {test} from 'node:test';
import assert from 'node:assert/strict';
import {composerStatistics} from '../dist/research-view.js';
import {decodeHostMessage} from '../dist/contracts.js';

test('composer counters retain unknowns, actual reported zero, and archival provenance separately',()=>{
 assert.equal(composerStatistics(undefined,undefined,undefined).text,'轮次 — · 工具 — · 速度 — TPS');
 assert.equal(composerStatistics({rounds:0,toolCalls:0,currentTps:0},undefined,undefined).text,'轮次 0 · 工具 0 · 速度 0.00 TPS');
 assert.equal(composerStatistics({averageTps:52.34,peakTps:67},undefined,undefined).text,'轮次 — · 工具 — · 速度 — TPS');
 const archive={coverage:'observed_only',linkedPhysicalTurns:3,distinctObservedToolCalls:8,averageWallTps:98.2};
 assert.equal(composerStatistics(undefined,archive,undefined).text,'轮次 3 · 工具 8 · 速度 — TPS');
 assert.match(composerStatistics(undefined,archive,undefined).detail,/非实时总量/);
 assert.equal(composerStatistics(undefined,undefined,{availability:'available',totalTurns:4,hasMore:false}).text,'轮次 4 · 工具 — · 速度 — TPS');
 assert.equal(composerStatistics(undefined,undefined,{availability:'available',totalTurns:4,hasMore:true}).text,'轮次 — · 工具 — · 速度 — TPS');
 assert.equal(composerStatistics(undefined,undefined,{availability:'missing',totalTurns:0}).text,'轮次 — · 工具 — · 速度 — TPS');
});
test('read-only layout does not require or accept live provider/policy capabilities',()=>{
 const snapshot={projectId:'project',taskId:'task',revision:1,taskTitle:'Task',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',taskCounts:{done:0,total:0},todoCounts:{done:0,total:0},transcriptAvailable:false}};
 const decode=s=>decodeHostMessage({version:1,type:'research.snapshot',snapshot:s});
 assert.ok(decode(snapshot));
 for(const injected of [{stats:{quotaRemainingPercent:70,context:{used:1,size:2}}},{agents:{choices:[{id:'fake',label:'Model'}]}},{policy:{mode:'scoped_auto',allowedModes:['scoped_auto'],rows:[{operation:'execute',inside:true,outside:false,editable:true}]}},{canSend:true},{canVoice:true},{composerCapabilities:{mcp:[{title:'Unauthorized device-wide server'}]}}]){
   assert.equal(decode({...snapshot,...injected}),undefined);
 }
});

// Minimal inert DOM test double, not a browser or CSS/layout test. It mounts
// the actual production view and records the real control handlers/children.
class DomNode extends EventTarget {
 constructor(tag){super();this.tagName=tag;this.children=[];this.className='';this.attributes=new Map();this.style={setProperty:(k,v)=>this.style[k]=v};this.dataset={};this.disabled=false;this.hidden=false;this.scrollHeight=72;this.scrollTop=0;this.clientHeight=0;this.value='';this.content=''}
 set textContent(v){this.content=v;this.children=[]}
 get textContent(){return this.content+this.children.map(n=>n.textContent??String(n)).join('')}
 get childElementCount(){return this.children.length}
 append(...nodes){for(const n of nodes){n.parentElement=this;this.children.push(n)}}
 prepend(...nodes){for(const n of nodes)n.parentElement=this;this.children.unshift(...nodes)}
 replaceChildren(...nodes){for(const n of this.children)n.parentElement=undefined;this.children=[];this.append(...nodes)}
 contains(n){return n===this||this.children.some(c=>c.contains?.(n))}
 get isConnected(){return this.tagName==='main'||!!this.parentElement?.isConnected}
 remove(){if(this.parentElement){const parent=this.parentElement;parent.children=parent.children.filter(n=>n!==this);this.parentElement=undefined}}

 setAttribute(k,v){this.attributes.set(k,String(v))}
 getAttribute(k){return this.attributes.get(k)??null}
 querySelector(selector){
  if(selector===':scope > .popup')return this.children.find(n=>n.className.split(' ').includes('popup'))??null;
  if(selector.includes('button[aria-expanded="true"]')){const scope=selector.startsWith('.composer-shell ')?this.querySelector('.composer-shell'):this;return scope?descendants(scope).find(n=>n.tagName==='button'&&n.getAttribute('aria-expanded')==='true'&&(!selector.includes(':not(:disabled)')||!n.disabled))??null:null}
  return descendants(this).find(n=>selector.startsWith('.')?n.className.split(' ').includes(selector.slice(1)):n.tagName===selector)??null
 }
 click(){if(!this.disabled)this.onclick?.()}
 focus(){this.ownerDocument.activeElement=this}
 setSelectionRange(){}
}
const descendants=n=>[...n.children,...n.children.flatMap(c=>c instanceof DomNode?descendants(c):[])];
const cls=(root,name)=>descendants(root).filter(n=>n.className?.split(' ').includes(name));
const label=(root,name)=>descendants(root).find(n=>n.getAttribute?.('aria-label')===name);
const buttons=root=>descendants(root).filter(n=>n.tagName==='button');
test('actual ResearchView mounts the entire disabled composer and only authorized live inputs emit intents',async()=>{
 const {ResearchView}=await import('../dist/research-view.js');
 const oldDocument=globalThis.document,oldFrame=globalThis.requestAnimationFrame;
 const root=new DomNode('main'),intents=[];
 globalThis.document=Object.assign(new EventTarget(),{activeElement:null,defaultView:{navigator:{}},createElement:t=>{const node=new DomNode(t);node.ownerDocument=globalThis.document;return node}});root.ownerDocument=globalThis.document;
 globalThis.requestAnimationFrame=f=>{f();return 0};
 try{
   const view=new ResearchView(root,{send:m=>intents.push(m)});
   const snapshot={projectId:'00000000-0000-4000-8000-000000000001',taskId:'00000000-0000-4000-8000-000000000002',revision:1,taskTitle:'Synthetic',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
   const apply=s=>assert.equal(view.applyHostMessage({version:1,type:'research.snapshot',snapshot:s}),true);
   apply(snapshot);
   let shell=cls(root,'composer-shell')[0],input=shell.querySelector('textarea');
   assert.equal(input.readOnly,true);assert.equal(input.rows,3);assert.equal(input.style.height,'78px');
   assert.equal(buttons(shell).length,12);assert.deepEqual(buttons(shell).filter(n=>!n.disabled).map(n=>n.className),["iconbtn composer-capability-button","meta-control ring-button"]);assert.deepEqual(cls(shell,'composer-input-actions')[0].children.flatMap(n=>n.tagName==='button'?[n.children[0].src.split('/').at(-1)]:n.className.includes('dropdown')?[n.children[0].children[0].src.split('/').at(-1)]:[]),['at-sign.svg','add.svg','grid.svg','mic.svg','send.svg']);
   assert.equal(cls(shell,'toolbar-stats')[0].textContent,'轮次 — · 工具 — · 速度 — TPS');
   assert.deepEqual(cls(shell,'quota-control').map(n=>n.children[0].textContent),['—%','—']);assert.equal(cls(shell,'context-unknown').length,1);
   // Local-only capability display does not imply an empty or selected
   // directory, and cannot issue host commands.
   label(shell,'能力').click();shell=cls(root,'composer-shell')[0];
   let card=cls(shell,'composer-capability-card')[0],tabs=cls(card,'composer-capability-tab');
   assert.equal(cls(shell,'composer-capability-card').length,1);assert.equal(document.activeElement,label(shell,'能力'));
   assert.deepEqual(tabs.map(t=>t.textContent),['MCP','Subagent','Skills','Workflow']);
   for(let i=0;i<tabs.length;i++){
     tabs[i].onmouseenter();
     assert.equal(tabs[i].getAttribute('aria-selected'),'true');
     assert.equal(cls(card,'composer-capability-unavailable')[0].textContent,'当前会话能力列表暂不可用');
     assert.equal(buttons(card).length,4);
   }
   assert.equal(intents.length,0);const previousShell=shell;label(shell,'能力').click();shell=cls(root,'composer-shell')[0];assert.equal(shell,previousShell);assert.equal(cls(shell,'composer-capability-card').length,0);
   buttons(shell).filter(n=>n.disabled).forEach(n=>n.click());assert.equal(intents.length,0);
   cls(shell,'ring-button')[0].click();shell=cls(root,'composer-shell')[0];
   assert.deepEqual(cls(shell,'context-breakdown')[0].children.filter(n=>n.tagName==='dd').map(n=>n.textContent),['—','—','—','—']);
   assert.ok(cls(shell,'usage-panel')[0].textContent.includes('— / —'));
   assert.match(label(shell,'模型').title,/上下文窗口：—\n最大输出：—\n能力：—/);
   assert.equal(cls(shell,'usage-panel')[0].children.filter(n=>n.tagName==='dl').length,1);
   cls(shell,'ring-button')[0].click();
   const {progress,...base}=snapshot;
   const active={...base,revision:2,status:'running',canSend:true,canVoice:true,canAttach:true,contextChoices:[{id:'context',label:'Actual selected reference'}],agents:{currentId:'a',choices:[{id:'a',label:'ACP Agent'}]},models:{currentId:'old',choices:[{id:'old',label:'Model A'},{id:'new',label:'Model B'}]},thinking:{currentId:'high',choices:[{id:'high',label:'高'}]},policy:{mode:'scoped_auto',allowedModes:['manual','scoped_auto'],rows:[{operation:'read',inside:true,outside:false,editable:true},{operation:'edit',inside:true,outside:false,editable:true},{operation:'execute',inside:true,outside:false,editable:true}]},stats:{rounds:8,toolCalls:12,currentTps:42.12,quotaRemainingPercent:92,balance:{amount:12.34,currency:'CNY'},context:{used:53000,size:200000,conversation:24000,tools:0}}};
   apply(active);shell=cls(root,'composer-shell')[0];
   label(shell,'能力').click();shell=cls(root,'composer-shell')[0];
   card=cls(shell,'composer-capability-card')[0];tabs=cls(card,'composer-capability-tab');tabs[2].click();
   assert.equal(cls(card,'composer-capability-unavailable')[0].textContent,'当前会话能力列表暂不可用');
   assert.equal(intents.length,0);label(shell,'能力').click();shell=cls(root,'composer-shell')[0];
   assert.equal(cls(shell,'toolbar-stats')[0].textContent,'轮次 8 · 工具 12 · 速度 42.12 TPS');
   assert.deepEqual(cls(shell,'quota-control').map(n=>n.children[0].textContent),['92%','￥12.34']);assert.equal(cls(shell,'ring')[0].style['--used'],'26.5%');
   cls(shell,'ring-button')[0].click();shell=cls(root,'composer-shell')[0];
   assert.deepEqual(cls(shell,'context-breakdown')[0].children.filter(n=>n.tagName==='dd').map(n=>n.textContent),['0.00','24.00k','—','—']);
   assert.match(label(shell,'模型').title,/上下文窗口：200\.00k\n最大输出：—\n能力：—/);
   assert.equal(cls(shell,'usage-panel')[0].children.filter(n=>n.tagName==='dl').length,1);
   assert.doesNotMatch(cls(shell,'usage-panel')[0].textContent,/最大输出|TPS|RPM|工具轮次|模型档位/);
   assert.equal(intents.length,0);cls(shell,'ring-button')[0].click();shell=cls(root,'composer-shell')[0];
   label(shell,'自动授权').click();shell=cls(root,'composer-shell')[0];
   assert.deepEqual(descendants(cls(shell,'policy-scope-grid')[0]).filter(n=>n.tagName==='input').map(n=>n.checked),[true,false,true,false,true,false]);
   const edit=label(shell,'编辑 项目内');edit.checked=false;edit.onchange();assert.equal(edit.checked,true);assert.deepEqual(intents.at(-1).command,{kind:'set_policy',operation:'edit',scope:'inside',enabled:false});
   label(shell,'自动授权').click();shell=cls(root,'composer-shell')[0];label(shell,'模型').click();shell=cls(root,'composer-shell')[0];buttons(shell).find(b=>b.textContent==='Model B').click();assert.deepEqual(intents.at(-1).command,{kind:'choose',field:'model',id:'new'});
   shell=cls(root,'composer-shell')[0];label(shell,'语音输入').click();assert.deepEqual(intents.at(-1).command,{kind:'voice_input'});
   input=shell.querySelector('textarea');input.value='Exact draft';input.oninput();label(shell,'发送').click();const submission=intents.at(-1);assert.deepEqual(submission.command,{kind:'submit',text:'Exact draft'});
   apply({...active,revision:3,canSend:false,canStop:true,submissionResult:{requestId:submission.requestId,accepted:true}});shell=cls(root,'composer-shell')[0];assert.equal(shell.querySelector('textarea').value,'');label(shell,'暂停').click();assert.deepEqual(intents.at(-1).command,{kind:'stop'});
   const count=intents.length;
   assert.equal(view.applyCoordinatorSnapshot({projectId:snapshot.projectId,generation:'1',viewRevision:4,main:{conversationId:'00000000-0000-4000-8000-000000000003',revision:'1',phase:'closed',name:'Coordinator',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}}),true);
   shell=cls(root,'composer-shell')[0];assert.deepEqual(buttons(shell).filter(n=>!n.disabled).map(n=>n.className),["iconbtn composer-capability-button","meta-control ring-button"]);buttons(shell).forEach(n=>n.click());assert.equal(intents.length,count);
 }finally{globalThis.document=oldDocument;globalThis.requestAnimationFrame=oldFrame}
});

test('native owner uses the canonical header and composer without acquiring ordinary command rights',async()=>{
 const {ResearchView}=await import('../dist/research-view.js');
 const {decodeNativeResearchView}=await import('../dist/native-research-contract.js');
 const oldDocument=globalThis.document,oldFrame=globalThis.requestAnimationFrame;
 globalThis.document={activeElement:null,defaultView:{navigator:{}},createElement:t=>{const node=new DomNode(t);node.ownerDocument=globalThis.document;return node}};
 globalThis.requestAnimationFrame=f=>{f();return 0};
 try{
   const ordinaryRoot=new DomNode('main'),ownerRoot=new DomNode('main'),ordinaryIntents=[],ownerIntents=[];
   const canonical=new ResearchView(ordinaryRoot,{send:m=>ordinaryIntents.push(m)});
   const owner=new ResearchView(ownerRoot,{send:()=>assert.fail('owner acquired ordinary command route')});
   const ordinary={projectId:'00000000-0000-4000-8000-000000000001',taskId:'00000000-0000-4000-8000-000000000002',revision:1,taskTitle:'研究任务',role:'verifier',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
   assert.ok(canonical.applyHostMessage({version:1,type:'research.snapshot',snapshot:ordinary}));
   const raw={version:1,type:'nativeResearch.snapshot',revision:1,locale:'zh-CN',kind:'manual',role:'verifier',title:'研究任务',state:{phase:'ready',canStart:false,canSend:true,canStop:false,canClose:true,canReclaim:false,archiveFailed:false,workerReaped:false},messages:[],hasMore:false,busy:false};
   let current=decodeNativeResearchView(raw),draft='';
   assert.ok(current);
   const render=()=>{const exact=current;const hdr=owner.renderNativeOwnerHeader(exact,{refresh:()=>ownerIntents.push([exact.revision,'refresh']),canRefresh:true,additional:[],isCurrent:()=>exact===current},render);const composer=owner.renderNativeOwnerComposer({view:exact,draft,isCurrent:()=>current===exact,onDraft:x=>{if(current===exact)draft=x},onIntent:(op,text)=>{assert.equal(current,exact);ownerIntents.push([exact.revision,op,text])},rerender:render,statusHint:'Ctrl+Enter 发送'});ownerRoot.replaceChildren(hdr.head,composer)};
   render();
   const shape=(n)=>[n.tagName,n.className,n.children.map(shape)];
   let c=cls(ownerRoot,'composer-shell')[0],h=cls(ownerRoot,'task-head')[0];
   assert.deepEqual(shape(c),shape(cls(ordinaryRoot,'composer-shell')[0]));
   assert.deepEqual(shape(h),shape(cls(ordinaryRoot,'task-head')[0]));
   assert.equal(cls(c,'context-unknown').length,1);
   assert.deepEqual(cls(c,'quota-control').map(n=>n.children[0].textContent),['—%','—']);
   assert.equal(label(c,'模型').disabled,true);
   label(c,'能力').click();c=cls(ownerRoot,'composer-shell')[0];
   assert.deepEqual(cls(c,'composer-capability-tab').map(x=>x.textContent),['MCP','Subagent','Skills','Workflow']);
   assert.equal(cls(c,'composer-capability-unavailable')[0].textContent,'当前会话能力列表暂不可用');
   label(c,'能力').click();c=cls(ownerRoot,'composer-shell')[0];cls(c,'ring-button')[0].click();c=cls(ownerRoot,'composer-shell')[0];
   assert.deepEqual(cls(c,'context-breakdown')[0].children.filter(n=>n.tagName==='dd').map(n=>n.textContent),['—','—','—','—']);
   assert.equal(ownerIntents.length,0);cls(c,'ring-button')[0].click();c=cls(ownerRoot,'composer-shell')[0];
   let input=c.querySelector('textarea');input.value='核对原文';input.oninput();
   let send=label(c,'发送');send.click();send.click();
   assert.deepEqual(ownerIntents,[[1,'send','核对原文']]);
   cls(c,'ring-button')[0].click();c=cls(ownerRoot,'composer-shell')[0];assert.equal(label(c,'发送').disabled,true);cls(c,'ring-button')[0].click();c=cls(ownerRoot,'composer-shell')[0];
   const staleRefresh=label(h,'刷新'),staleSend=send;
   current=decodeNativeResearchView({...raw,revision:2,state:{...raw.state,phase:'running',canSend:false,canStop:true}});render();
   staleRefresh.click();staleSend.onclick();
   assert.equal(ownerIntents.length,1);
   c=cls(ownerRoot,'composer-shell')[0];label(c,'暂停').click();
   assert.deepEqual(ownerIntents.at(-1),[2,'stop',undefined]);
   current=decodeNativeResearchView({...raw,revision:3,state:{...raw.state,phase:'closed',canSend:false,canClose:false,workerReaped:true},canReplaceTask:true});render();
   c=cls(ownerRoot,'composer-shell')[0];input=c.querySelector('textarea');input.value='/newtask extra';input.oninput();
   assert.equal(input.getAttribute('aria-invalid'),'true');assert.equal(label(c,'发送').disabled,true);
   input.value='/newtask';input.oninput();label(c,'新任务').click();
   assert.deepEqual(ownerIntents.at(-1),[3,'newtask',undefined]);
   current=decodeNativeResearchView({...raw,revision:4,state:{...raw.state,phase:'failed',canStart:true,canSend:false,canClose:false,workerReaped:true}});render();
   c=cls(ownerRoot,'composer-shell')[0];label(c,'Agent').click();c=cls(ownerRoot,'composer-shell')[0];label(c,'连接 Agent').click();assert.deepEqual(ownerIntents.at(-1),[4,'start',undefined]);
   assert.equal(ordinaryIntents.length,0);
 }finally{globalThis.document=oldDocument;globalThis.requestAnimationFrame=oldFrame}
});
