import {TestBed,DeferBlockBehavior} from '@angular/core/testing';
import {describe,it,expect,afterEach,vi} from 'vitest';
import type {ResearchSnapshot,CommandEnvelope} from '../../../../src/contracts.js';
import {RESEARCH_COMPOSER_HOST} from '../research-composer/composer-store';
import {ResearchConversation} from './research-conversation';
import {ResearchConversationStore} from './conversation-store';
import {projectMessageBlocks} from './message-blocks';
const projectId='7304eb65-955b-43c8-a852-2c95ff1a654a',taskId='7304eb65-955b-43c8-a852-2c95ff1a654b',attemptId='7304eb65-955b-43c8-a852-2c95ff1a654c';
function snapshot(revision=3,overrides:Partial<ResearchSnapshot>={}):ResearchSnapshot{return {
 projectId,taskId,revision,taskTitle:'真实任务',role:'executor',locale:'zh-CN',status:'running',
 todos:[{id:'todo-a',title:'核验输入',status:'running',startMs:1000},{id:'todo-b',title:'已验证',status:'done',startMs:1000,endMs:2000}],messages:[
 {id:'user-a',kind:'user',text:'A user question'},{id:'reply-a',kind:'assistant',text:'**Answer**\n\n<script>alert(1)</script>'}],
 canSend:true,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],...overrides
 };}
const progress=(generation='1',transcriptAvailable=true)=>({selection:'task' as const,projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:1,total:8},transcriptAvailable,projectGeneration:generation,lastAttemptId:attemptId,attempts:[{id:attemptId,status:'running' as const,times:{}}],taskRevision:'1'});
afterEach(()=>TestBed.resetTestingModule());
describe('ResearchConversation validated projection',()=>{
  function setup(){const sent:CommandEnvelope[]=[];TestBed.configureTestingModule({providers:[ResearchConversationStore,{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(intent:CommandEnvelope)=>sent.push(intent)}}]});return {sent,store:TestBed.inject(ResearchConversationStore)};}
  it('uses authoritative paged TODO counts and never fabricates a completion from status',()=>{
    const {store}=setup();expect(store.setSnapshot(snapshot(3,{progress:progress(),status:'completed'}))).toBe(true);
    const v=store.view()!;expect(v.todo.count).toBe('1/8');expect(v.todo.complete).toBe(false);expect(v.todo.current).toBe('核验输入');
    expect(v.messages.map(m=>m.variant)).toEqual(['human','api']);expect(v.messages.some(m=>m.title==='完成')).toBe(false);
    store.toggleSummary(v.scope);expect(store.view()!.header.expanded).toBe(false);expect(store.view()!.todo.open).toBe(false);
    store.toggleProgress(v.scope);expect(store.view()!.todo.open).toBe(true);
    store.setSnapshot(snapshot(4,{progress:progress()}));expect(store.view()!.todo.open).toBe(true);
  });
  it('rejects older generation and stale owner actions, validates exact task reference',()=>{
    const {store,sent}=setup();store.setSnapshot(snapshot(3,{progress:progress()}));
    const old=store.view()!.scope;
    expect(store.view()!.header.reference).toMatchObject({kind:'task',projectGeneration:'1',taskRevision:'1',taskId});
    store.setSnapshot(snapshot(4,{progress:progress('2')}));
    expect(store.setSnapshot(snapshot(5,{progress:progress('1')}))).toBe(false);
    expect(store.dispatch(old,{kind:'select_task',taskId:'forged'})).toBe(false);
    expect(store.dispatch(store.view()!.scope,{kind:'select_task',taskId:'forged'})).toBe(false);
    expect(sent).toHaveLength(0);
  });
  it('does not repeat recorded transcript while live messages exist; rejects history from wrong scope',()=>{
    const {store}=setup();
    store.setSnapshot(snapshot(3,{progress:progress()}));
    const history={projectId,generation:'1',viewRevision:3,taskId,attemptId,claimRevision:'1',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:1000,endedMs:2000,outcome:'completed',profileName:'configured model',userText:'previous input',assistantText:'previous answer'}]};
    expect(store.setHistory({...history,attemptId:projectId})).toBe(false);
    expect(store.setHistory(history)).toBe(true);expect(store.view()!.messages).toHaveLength(2);
    store.setSnapshot(snapshot(4,{progress:progress(),messages:[]}));
    expect(store.setHistory(history)).toBe(false);expect(store.setHistory({...history,viewRevision:4})).toBe(true);
    expect(store.view()!.messages.map(m=>m.text)).toEqual(['previous input','previous answer']);
  });
  it('binds an authoritative coordinator main to the project scope without equating task and main IDs',()=>{
    const {store}=setup();
    const main={projectId,generation:'1',viewRevision:3,main:{conversationId:taskId,revision:'2',phase:'active',name:'Coordinator',title:'协调研究',summary:'正在核验',todoCounts:{done:0,total:1},todos:[{id:'7304eb65-955b-43c8-a852-2c95ff1a654d',title:'核验文献',status:'pending'}],delegations:[],hasMoreDelegations:false}};
    // The shared host decoder forbids task-specific metadata on a project
    // and a real project read projection has no conversation send authority.
    expect(store.setSnapshot(snapshot(3,{taskId:projectId,progress:{...progress(),selection:'project'},messages:[]}))).toBe(false);
    const project:ResearchSnapshot={projectId,taskId:projectId,revision:3,taskTitle:'Research',locale:'zh-CN',status:'pending',todos:[],messages:[],
      canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
      progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false}};
    expect(store.setSnapshot(project)).toBe(true);
    expect(store.setCoordinator({...main,viewRevision:2})).toBe(false);
    expect(store.setCoordinator(main)).toBe(true);
    expect(store.view()!.header.title).toBe('协调研究');
    expect(store.view()!.header.reference).toMatchObject({kind:'coordinator',conversationId:taskId,mainRevision:'2'});
    expect(store.view()!.todo.current).toBe('核验文献');
  });
  it('parses safe Markdown without HTML execution or external fetching',()=>{
    const blocks=projectMessageBlocks('# Header\n\n**strong** and `code`\n\n<img src=x onerror=alert(1)>\n\n```latex\na+b\n```',true);
    expect(blocks.some(x=>x.kind==='heading')).toBe(true);expect(blocks.some(x=>x.runs.some(r=>r.style==='strong'&&r.text==='strong'))).toBe(true);
    expect(blocks.some(x=>x.kind==='literal'&&x.runs[0]?.text.includes('onerror'))).toBe(true);expect(blocks.find(x=>x.kind==='rich')?.reference?.batch.inputs[0]?.language).toBe('latex');
  });
});
describe('ResearchConversation actual Angular DOM',()=>{
  it('keeps a physical message node on revision update, overlays TODO independently and treats markup as inert',async()=>{
    TestBed.configureTestingModule({imports:[ResearchConversation]});
    await TestBed.compileComponents();
    const fixture=TestBed.createComponent(ResearchConversation);
    fixture.componentRef.setInput('snapshot',snapshot(3,{progress:progress()}));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    const root:HTMLElement=fixture.nativeElement,first=root.querySelector('article.message.human');
    expect(first).not.toBeNull();expect(root.querySelector('article.message.api strong')?.textContent).toBe('Answer');
    expect(root.querySelector('article script')).toBeNull();
    root.querySelector<HTMLButtonElement>('.todo-disclosure')!.click();fixture.detectChanges();expect(root.querySelector('.todo-overlay')).not.toBeNull();
    root.querySelector<HTMLButtonElement>('button[aria-label="折叠摘要"]')!.click();fixture.detectChanges();expect(root.querySelector('.todo-overlay')).not.toBeNull();
    fixture.componentRef.setInput('snapshot',snapshot(4,{progress:progress()}));fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
    expect(root.querySelector('article.message.human')).toBe(first);expect(root.querySelector('.todo-overlay')).not.toBeNull();
  });
});

// A controlled archive fixture exercises the exact production mapper; no
// fabricated completion is ever added to the real workbench runtime.
const png='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==';
const fullReport=[
 '# Verified report','| Item | Value |\n|---|---|\n| Test | 42 |',
 '~~~latex\n\\frac{a}{b}\n~~~',
 '~~~svg\n<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><rect width="10" height="10"/></svg>\n~~~',
 '~~~png\n'+png+'\n~~~',
 '~~~html\n<section><h3>Static report</h3><p>Checked result</p></section>\n~~~'
].join('\n\n');
const metrics={tokenBasis:'provider_turn',observedModelCalls:1,inputTotal:100,read:60,write:10,readCache:40,writeCache:0,
 cacheHitPercent:40,providerTools:{started:2,completed:1,failed:1,denied:0,unresolved:0},
 nativeTools:{started:1,completed:1,failed:0,denied:0,unresolved:0},toolRounds:1,toolCountsTruncated:true};
const archivedTurn={index:0,startedMs:1000,endedMs:1010,outcome:'completed',profileName:'Actual profile',userText:'Neutral task instruction',assistantText:fullReport,metrics};
const archive={projectId,generation:'1',viewRevision:3,taskId,attemptId,claimRevision:'1',availability:'available',totalTurns:1,turns:[archivedTurn],hasMore:false};
const completion={toolName:'complete',journalSequence:'21',committedMs:1100,outcome:'completed',report:fullReport,checklist:[{item:'internal-checklist-id',done:true}],dependencies:[{id:'internal-dependency-id',resolved:true}],duplicateTurnIndex:0};
function setupArchiveStore(){
 TestBed.configureTestingModule({providers:[ResearchConversationStore]});
 const store=TestBed.inject(ResearchConversationStore);
 expect(store.setSnapshot(snapshot(3,{progress:progress('1',false),status:'completed',messages:[],canSend:false}))).toBe(true);
 return store;
}
describe('Exact archived API completion card',()=>{
 it('replaces only the witnessed duplicate at its original turn and never invents invocation times',()=>{
  const store=setupArchiveStore();
  const later={...archivedTurn,index:1,startedMs:1200,endedMs:1300,userText:'Follow-up',assistantText:'Different reply'};
  expect(store.setHistory({...archive,totalTurns:2,turns:[archivedTurn,later],completion})).toBe(true);
  const v=store.view()!,rows=v.messages;
  expect(rows.map(m=>m.kind)).toEqual(['coordinator_input','complete','coordinator_input','assistant']);
  expect(rows[0]?.variant).toBe('coordinator');
  const card=rows[1]!;
  expect(card.times.map(x=>x.text.split(' ')[0])).toEqual(['轮次开始','轮次结束','记录时间']);
  expect(card.times.map(x=>x.datetime)).toEqual([new Date(1000).toISOString(),new Date(1010).toISOString(),new Date(1100).toISOString()]);
  expect(card.statistics).toContain('Native 工具 1/1');
  expect(card.statistics).toContain('供应商工具 1/2 (失败 1)');
  expect(card.statistics).toContain('观测模型调用 1');
  expect(card.statistics.some(s=>s.startsWith('调用历时'))).toBe(false);
  for(const forged of [{...completion,duplicateTurnIndex:1},{...completion,report:'not exact'},{...completion,actualTiming:{startedMs:1008,endedMs:1003,elapsedMs:5}},{...completion,checklist:[{item:'pending',done:false}]}]){
   expect(store.setHistory({...archive,totalTurns:2,turns:[archivedTurn,later],completion:forged})).toBe(false);
  }
  expect(store.setHistory({...archive,turns:[{...archivedTurn,sourceTruncated:true}],completion})).toBe(false);
  expect(store.setHistory({...archive,totalTurns:2,turns:[archivedTurn,{...later,assistantText:fullReport}],completion})).toBe(false);
  expect(store.view()!.messages[1]?.kind).toBe('complete');
 });
 it('preserves standalone receipt independently of equal text, live report, or missing history',()=>{
  const store=setupArchiveStore();
  const {duplicateTurnIndex:_ignored,...standalone}=completion;
  expect(store.setHistory({...archive,completion:standalone})).toBe(true);
  expect(store.view()!.messages.map(m=>m.kind)).toEqual(['coordinator_input','assistant','complete']);
  const card=store.view()!.messages.at(-1)!;
  expect(card.times.map(t=>t.text.split(' ')[0])).toEqual(['记录时间']);expect(card.statistics).toEqual([]);
  expect(store.setSnapshot(snapshot(4,{progress:progress('1',false),status:'completed',messages:[],canSend:false}))).toBe(true);
  expect(store.setHistory({...archive,viewRevision:4,availability:'missing',totalTurns:0,turns:[],completion:standalone})).toBe(true);
  expect(store.view()!.historyUnavailable).toBe('记录缺失');
  expect(store.view()!.messages.map(m=>m.kind)).toEqual(['complete']);
  expect(store.setSnapshot(snapshot(5,{progress:progress(),status:'completed',messages:[{id:'completion-21',kind:'report',text:fullReport}]}))).toBe(true);
  expect(store.setHistory({...archive,viewRevision:5,completion:standalone})).toBe(true);
  expect(store.view()!.messages.map(m=>m.kind)).toEqual(['report','complete']);
  expect(new Set(store.view()!.messages.map(m=>m.id)).size).toBe(2);
 });
 it('keeps explicit before-dispatch cancellation and legacy token scope without invented zero metrics',()=>{
  const store=setupArchiveStore();
  expect(store.setHistory({...archive,turns:[{...archivedTurn,assistantText:'',outcome:'cancelled_before_dispatch',metrics:{tokenBasis:'legacy_response_unknown_scope',observedModelCalls:0}}]})).toBe(true);
  const card=store.view()!.messages.at(-1)!;
  expect(card.title).toBe('发送前取消');expect(card.showBody).toBe(false);
  expect(card.statistics).toEqual(['旧记录：Token 范围未知','观测模型调用 0']);
  expect(card.times).toHaveLength(2);
 });
 it('renders actual native invocation timing, whole-turn stats and safe rich report in one real Angular completion card',async()=>{
  TestBed.configureTestingModule({imports:[ResearchConversation],deferBlockBehavior:DeferBlockBehavior.Playthrough});
  await TestBed.compileComponents();
  const fixture=TestBed.createComponent(ResearchConversation);
  fixture.componentRef.setInput('snapshot',snapshot(3,{progress:progress('1',false),status:'completed',messages:[],canSend:false}));
  fixture.componentRef.setInput('history',{...archive,completion:{...completion,actualTiming:{startedMs:1003,endedMs:1008,elapsedMs:5}}});
  await fixture.whenStable();fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  const root:HTMLElement=fixture.nativeElement,cards=root.querySelectorAll('article[data-kind="complete"]');
  expect(cards).toHaveLength(1);
  const card=cards[0]!,header=card.querySelector('.message-header')!,body=card.querySelector('lit-message-body')!;
  expect(root.querySelector('article[data-kind="coordinator_input"].coordinator')).not.toBeNull();
  expect(card.classList.contains('api')).toBe(true);
  expect(header.querySelector('.card-title-row>span')?.textContent).toBe('完成');
  const times=[...header.querySelectorAll('time')];
  expect(times.map(t=>t.textContent?.split(' ')[0])).toEqual(['开始','结束']);
  expect(times.map(t=>t.getAttribute('datetime'))).toEqual([new Date(1003).toISOString(),new Date(1008).toISOString()]);
  expect(header.querySelector('.card-times')?.getAttribute('title')).toContain('记录时间');
  const stats=header.querySelector('.card-stats')?.textContent;
  expect(stats).toContain('调用历时 5ms');expect(stats).toContain('供应商工具 1/2');expect(stats).toContain('Native 工具 1/1');
  expect(stats).toContain('输入 100.00');expect(stats).toContain('输出 10.00');expect(stats).toContain('写缓存 0.00');
  expect(stats).not.toContain('读取 ');expect(header.querySelector('img,svg')).toBeNull();
  for(const selector of ['table','math mfrac','svg rect','img','section h3'])expect(body.querySelector(selector),selector).not.toBeNull();
  expect(body.querySelector('.rich-fallback')).toBeNull();expect(body.querySelector('section h3')?.textContent).toBe('Static report');
  expect(body.textContent).not.toContain('internal-checklist-id');expect(body.textContent).not.toContain('internal-dependency-id');
  expect(body.querySelector('script,iframe,object')).toBeNull();
  fixture.destroy();
 });
});

it('copies only exact task reference and ignores a retired clipboard receipt',async()=>{
 const original=Object.getOwnPropertyDescriptor(navigator,'clipboard');
 const written:string[]=[];let resolvePending:(()=>void)|undefined;
 const writeText=vi.fn(async(text:string)=>{written.push(text);});
 Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText}});
 vi.stubGlobal('ClipboardItem',undefined);
 const sent:CommandEnvelope[]=[];
 TestBed.configureTestingModule({imports:[ResearchConversation],providers:[{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(v:CommandEnvelope)=>sent.push(v)}}]});
 const fixture=TestBed.createComponent(ResearchConversation),root:HTMLElement=fixture.nativeElement;
 const draw=async()=>{fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();};
 const p={...progress(),permanentTitle:'提取证据',committedSummary:{source:{projectId,projectGeneration:'1',taskId,taskRevision:'1',sourceRevision:'2',attemptId},profile:{profileId:'recorded-profile',profileRevision:'1'},title:'提取证据',overview:'真实摘要',committedAtMs:1100,legacyText:false}};
 const button=()=>root.querySelector<HTMLButtonElement>('button[aria-label="复制任务引用"]')!;
 const decode=(v:string)=>{expect(v.startsWith('litshop-task-ref:v1:')).toBe(true);const bytes=Uint8Array.from(atob(v.split(':')[2]!.replace(/-/g,'+').replace(/_/g,'/')),ch=>ch.charCodeAt(0));return JSON.parse(new TextDecoder().decode(bytes));};
 try{
  fixture.componentRef.setInput('snapshot',snapshot(3,{progress:p,taskTitle:'原始任务标题'}));await draw();
  expect(root.querySelector('.task-title')?.textContent).toBe('提取证据');expect(root.querySelector('.task-title')?.getAttribute('title')).toBe('原始任务标题');
  button().click();await vi.waitFor(()=>{fixture.detectChanges();expect(root.querySelector('[role="status"]')?.textContent).toBe('已复制任务引用');});
  expect(decode(written[0]!)).toEqual({version:1,kind:'task',projectId,projectGeneration:'1',taskId,taskRevision:'1',title:'提取证据',role:'executor',summary:'真实摘要',status:'running'});
  const stale=fixture.componentInstance.store.view()!.scope;
  const {committedSummary:_old,...retry}=p;
  fixture.componentRef.setInput('snapshot',snapshot(4,{progress:{...retry,taskRevision:'2'},status:'pending',taskTitle:'原始任务标题',canSend:false}));await draw();
  await fixture.componentInstance.store.copy(stale);expect(written).toHaveLength(1);
  writeText.mockImplementationOnce(text=>{written.push(text);return new Promise<void>(resolve=>{resolvePending=resolve;});});
  button().click();expect(decode(written[1]!)).toEqual({version:1,kind:'task',projectId,projectGeneration:'1',taskId,taskRevision:'2',title:'提取证据',role:'executor',status:'pending'});
  fixture.componentRef.setInput('snapshot',snapshot(5,{taskId:'7304eb65-955b-43c8-a852-2c95ff1a654d',progress:progress(),taskTitle:'另一任务',canSend:false}));await draw();
  resolvePending!();await draw();expect(root.querySelector('[role="status"]')).toBeNull();
  writeText.mockRejectedValueOnce(new Error('clipboard denied'));button().click();await vi.waitFor(()=>{fixture.detectChanges();expect(root.querySelector('[role="status"]')?.textContent).toBe('复制失败');});
  expect(sent).toEqual([]);
 }finally{fixture.destroy();vi.unstubAllGlobals();if(original)Object.defineProperty(navigator,'clipboard',original);else Reflect.deleteProperty(navigator,'clipboard');}
});

it('opens genuine coordinator statistics from project selection, retires stale history and restores focus',async()=>{
 const mainId='7304eb65-955b-43c8-a852-2c95ff1a654d';
 const project:ResearchSnapshot={projectId,taskId:projectId,revision:3,taskTitle:'Research',locale:'zh-CN',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false}};
 const coordinator={projectId,generation:'1',viewRevision:3,main:{conversationId:mainId,revision:'2',phase:'active',name:'Coordinator',title:'真实协调',summary:'实际规划',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
 const history={projectId,generation:'1',viewRevision:3,conversationId:mainId,mainRevision:'2',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:1000,endedMs:2000,outcome:'completed',profileName:'Configured',userText:'核对方案',assistantText:'完成核对',metrics:{observedModelCalls:1,tokenBasis:'provider_turn',inputTotal:100,write:20,readCache:0,writeCache:0,elapsedMs:1000}}]};
 const sent:CommandEnvelope[]=[];
 TestBed.configureTestingModule({imports:[ResearchConversation],providers:[{provide:RESEARCH_COMPOSER_HOST,useValue:{send:(v:CommandEnvelope)=>sent.push(v)}}]});
 const fixture=TestBed.createComponent(ResearchConversation),root:HTMLElement=fixture.nativeElement;
 const draw=async()=>{fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();};
 fixture.componentRef.setInput('snapshot',project);fixture.componentRef.setInput('coordinator',coordinator);fixture.componentRef.setInput('history',history);await draw();
 const stats=root.querySelector<HTMLButtonElement>('button[aria-label="API 统计"]')!,dialog=root.querySelector<HTMLDialogElement>('dialog')!;
 Object.defineProperties(dialog,{showModal:{value:()=>{dialog.open=true;},configurable:true},close:{value:()=>{dialog.open=false;},configurable:true}});
 expect(root.querySelector('.task-title')?.textContent).toBe('真实协调');expect(stats.textContent).toContain('TPM:7.20k');
 expect(fixture.componentInstance.store.view()!.header.reference).toEqual({version:1,kind:'coordinator',projectId,projectGeneration:'1',conversationId:mainId,mainRevision:'2',title:'真实协调',role:'coordinator',summary:'实际规划'});
 stats.focus();stats.click();await draw();expect(dialog.open).toBe(true);expect(stats.getAttribute('aria-expanded')).toBe('true');
 expect(root.querySelectorAll('.aps-hit')).toHaveLength(1);root.querySelector('.aps-hit')!.dispatchEvent(new Event('pointerenter'));await draw();expect(root.querySelector('.aps-point')?.textContent).toContain('输入 100');
 expect(root.querySelector('.aps-summary')?.textContent).toContain('已记录历时');
 fixture.componentRef.setInput('snapshot',{...project,revision:4});fixture.componentRef.setInput('coordinator',{...coordinator,viewRevision:4,main:{...coordinator.main,revision:'3'}});await draw();
 expect(dialog.open).toBe(true);expect(root.querySelectorAll('.aps-hit')).toHaveLength(0);expect(stats.textContent).toContain('TPM:—');
 fixture.componentRef.setInput('history',{...history,viewRevision:4,mainRevision:'3',generation:'2'});await draw();expect(root.querySelectorAll('.aps-hit')).toHaveLength(0);
 fixture.componentRef.setInput('history',{...history,viewRevision:4,mainRevision:'3'});await draw();expect(root.querySelectorAll('.aps-hit')).toHaveLength(1);
 root.querySelector<HTMLButtonElement>('.lit-modal-close')!.focus();dialog.dispatchEvent(new Event('cancel',{cancelable:true}));await draw();
 expect(dialog.open).toBe(false);expect(stats.getAttribute('aria-expanded')).toBe('false');expect(document.activeElement).toBe(stats);expect(sent).toEqual([]);
 fixture.destroy();
});
