import {TestBed} from '@angular/core/testing';
import {describe,it,expect,afterEach} from 'vitest';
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
