import {TestBed} from '@angular/core/testing';
import {describe,it,expect,afterEach,vi} from 'vitest';
import type {ResearchSnapshot,CommandEnvelope} from '../../../../src/contracts.js';
import {ResearchPanelOwner,RESEARCH_OWNER_PORT,type ResearchOwnerIntent} from './research-owner';
import {mountResearchPanel} from './mount-research-panel';
const projectId='7304eb65-955b-43c8-a852-2c95ff1a654a',taskId='7304eb65-955b-43c8-a852-2c95ff1a654b',attemptId='7304eb65-955b-43c8-a852-2c95ff1a654c';
function page(revision=1,extras:Partial<ResearchSnapshot>={}):ResearchSnapshot{return {
 projectId,taskId,revision,taskTitle:'Research task',locale:'en-US',role:'executor',status:'running',todos:[],messages:[],
 canSend:true,canStop:false,canAttach:true,attachments:[],queueModes:[],queue:[],...extras
};}
const wrap=(snapshot:ResearchSnapshot)=>({version:1,type:'research.snapshot',snapshot});
const p=(g='1')=>({selection:'task' as const,projectTitle:'Research',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:true,projectGeneration:g,taskRevision:'1',lastAttemptId:attemptId,attempts:[{id:attemptId,status:'running' as const,times:{}}]});
afterEach(()=>TestBed.resetTestingModule());
describe('Research owner protocol',()=>{
 const setup=()=>{const sent:ResearchOwnerIntent[]=[];TestBed.configureTestingModule({providers:[ResearchPanelOwner,{provide:RESEARCH_OWNER_PORT,useValue:{send:(v:ResearchOwnerIntent)=>sent.push(v)}}]});const owner=TestBed.inject(ResearchPanelOwner);owner.start();return {owner,sent};};
 it('maps owner request IDs monotonically and remaps only matching submission receipts',()=>{
   const {owner,sent}=setup();owner.start();expect(sent).toEqual([{version:1,type:'research.ready'}]);
   expect(owner.receive(wrap(page(1,{progress:p()})))).toBe(true);
   const first=owner.scopes()[0]!;
   const intent:CommandEnvelope={version:1,type:'research.intent',projectId,taskId,expectedRevision:1,requestId:'composer-test-1',command:{kind:'submit',text:'question'}};
   expect(owner.dispatch(first.epoch,intent)).toBe(true);expect(owner.dispatch(first.epoch,intent)).toBe(false);
   expect(sent[1]).toMatchObject({requestId:'webview-1',command:{kind:'submit',text:'question'}});
   expect(owner.receive(wrap(page(2,{progress:p(),submissionResult:{requestId:'webview-1',accepted:true}})))).toBe(true);
   expect(owner.scopes()[0]!.snapshot?.submissionResult).toEqual({requestId:'composer-test-1',accepted:true});
   expect(owner.scopes()[0]!.epoch).toBe(first.epoch);
   expect(owner.dispatch(first.epoch,intent)).toBe(false);
   expect(owner.receive(wrap(page(1,{progress:p('2')})))).toBe(true);
   expect(owner.scopes()[0]!.epoch).not.toBe(first.epoch);
   expect(owner.dispatch(first.epoch,{...intent,requestId:'composer-test-2'})).toBe(false);
   const next=owner.scopes()[0]!;
   expect(owner.dispatch(next.epoch,{...intent,requestId:'composer-new-1'})).toBe(true);
   expect(sent[2]).toMatchObject({requestId:'webview-2'});
   expect(owner.receive(wrap(page(3,{progress:p('1')})))).toBe(false);
 });
 it('projects actual project topology and admits only the current task or coordinator',async()=>{
   const {owner,sent}=setup();
   const mainId='7304eb65-955b-43c8-a852-2c95ff1a654d';
   const project:ResearchSnapshot={projectId,taskId:projectId,revision:3,taskTitle:'Research',locale:'en-US',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
    progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Review paper',status:'running',taskRevision:'1',todoCounts:{done:0,total:1}}]}};
   expect(owner.receive(wrap(project))).toBe(true);
   expect(owner.board()?.nodes.map(n=>n.id)).toEqual(['task:'+taskId]);
   const c={projectId,generation:'1',viewRevision:3,main:{conversationId:mainId,revision:'2',phase:'active',name:'Coordinator',title:'Main task',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
   expect(owner.receive({version:1,type:'research.coordinator.offer',snapshot:c})).toBe(true);
   expect(owner.board()?.nodes.map(n=>n.id)).toEqual(['coordinator:'+mainId,'task:'+taskId]);
   const epoch=owner.scopes()[0]!.epoch;
   expect(owner.selectBoard(epoch,{kind:'task',id:mainId})).toBe(false);
   expect(owner.selectBoard(epoch-1,{kind:'task',id:taskId})).toBe(false);
   const q={projectId,generation:'1',revision:3,taskId,taskRevision:'1'},signal=new AbortController().signal;
   expect(await owner.detailLoader({...q,revision:2},signal)).toBeUndefined();
   expect(sent).toHaveLength(1);
   const pending=owner.detailLoader(q,signal);expect(sent.at(-1)).toMatchObject({type:'research.task-card-details.request',requestId:'card-detail-1',query:q});
   expect(owner.receive({version:1,type:'research.task-card-details.response',requestId:'card-detail-1',detail:{...q,total:1,hasMore:true,todos:[]}})).toBe(true);
   expect(await pending).toMatchObject({taskId,total:1});
   expect(owner.selectBoard(epoch,{kind:'task',id:taskId})).toBe(true);
   expect(sent.at(-1)).toMatchObject({requestId:'webview-1',command:{kind:'select_task',taskId}});
   expect(owner.selectBoard(epoch,{kind:'coordinator',id:mainId})).toBe(true);
   expect(sent.at(-1)).toMatchObject({type:'research.coordinator.select',conversationId:mainId});
 });
 it('checks exact coordinator offer, owner selection, independent main ID and exact task histories',()=>{
   const {owner,sent}=setup();
   owner.receive(wrap(page(3,{progress:p()})));
   const history={projectId,generation:'1',viewRevision:3,taskId,attemptId,claimRevision:'1',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:1000,endedMs:2000,outcome:'completed',profileName:'fixture',userText:'input',assistantText:'output'}]};
   expect(owner.receive({version:1,type:'research.task-history.snapshot',history:{...history,generation:'2'}})).toBe(false);
   expect(owner.receive({version:1,type:'research.task-history.snapshot',history})).toBe(true);
   expect(owner.scopes()[0]!.history).not.toBeNull();
   owner.receive({version:1,type:'research.clear'});
   // A project board is a read-only RPC projection, never a task session.
   expect(owner.receive(wrap(page(3,{taskId:projectId,progress:{...p(),selection:'project'}})))).toBe(false);
   const project:ResearchSnapshot={projectId,taskId:projectId,revision:3,taskTitle:'Research',locale:'en-US',status:'pending',todos:[],messages:[],
     canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
     progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false}};
   expect(owner.receive(wrap(project))).toBe(true);
   const c={projectId,generation:'1',viewRevision:3,main:{conversationId:taskId,revision:'2',phase:'active',name:'Coordinator',title:'Main task',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
   expect(owner.receive({version:1,type:'research.coordinator.snapshot',snapshot:c})).toBe(false);
   expect(owner.receive({version:1,type:'research.coordinator.offer',snapshot:c})).toBe(true);
   const epoch=owner.scopes()[0]!.epoch;expect(owner.selectCoordinator(epoch,2)).toBe(false);expect(owner.selectCoordinator(epoch,3)).toBe(true);
   expect(sent.at(-1)).toEqual({version:1,type:'research.coordinator.select',projectId,viewRevision:3,conversationId:taskId,mainRevision:'2'});
   expect(owner.receive({version:1,type:'research.coordinator.snapshot',snapshot:c})).toBe(true);
   expect(owner.scopes()[0]!.snapshot).toBeNull();expect(owner.scopes()[0]!.taskId).toBe(taskId);expect(owner.scopes()[0]!.epoch).not.toBe(epoch);
   expect(owner.receive({version:1,type:'research.handoff-history.snapshot',history:{}})).toBe(false);
 });
});
describe('Actual independently mounted Angular panel',()=>{
 it('preserves textarea/caret across same-scope polling, dispatches canonical typed command, remounts scope and unsubscribes',async()=>{
   const target=document.createElement('div'),sibling=document.createElement('span');target.append(sibling);document.body.append(target);
   const sent:ResearchOwnerIntent[]=[];let receive:((m:unknown)=>void)|undefined;let unsubscribed=false;
   const mount=await mountResearchPanel(target,{send:m=>{sent.push(m);},subscribe:handler=>{receive=handler;return()=>{unsubscribed=true;receive=undefined;};}});
   try{
     expect(sent[0]).toEqual({version:1,type:'research.ready'});
     receive!(wrap(page(1,{progress:p()})));
     await vi.waitFor(()=>expect(target.querySelector('textarea')).not.toBeNull());
     const area=target.querySelector('textarea')!;area.focus();area.value='native draft';area.dispatchEvent(new Event('input',{bubbles:true}));area.setSelectionRange(4,4);
     receive!(wrap(page(2,{progress:p(),stats:{rounds:2}})));
     await vi.waitFor(()=>expect(target.textContent).toContain('Turns 2'));
     expect(target.querySelector('textarea')).toBe(area);expect(area.value).toBe('native draft');expect(area.selectionStart).toBe(4);
     target.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!.click();
     await vi.waitFor(()=>expect(sent[1]).toMatchObject({version:1,type:'research.intent',projectId,taskId,expectedRevision:2,requestId:'webview-1',command:{kind:'submit',text:'native draft'}}));
     receive!(wrap(page(3,{progress:p(),submissionResult:{requestId:'webview-1',accepted:true}})));
     await vi.waitFor(()=>expect(area.value).toBe(''));
     receive!(wrap(page(1,{progress:p('2')})));
     await vi.waitFor(()=>expect(target.querySelector('textarea')).not.toBe(area));
     expect(sibling.parentNode).toBe(target);
   }finally{mount.destroy();}
   expect(unsubscribed).toBe(true);expect(target.querySelector('lit-research-panel')).toBeNull();expect(sibling.parentNode).toBe(target);
   expect(mount.receiveHostMessage(wrap(page(1)))).toBe(false);
   target.remove();
 });
});

it('renders the supplied project graph in the actual owned panel and clicks the exact coordinator',async()=>{
 const width=vi.spyOn(Element.prototype,'clientWidth','get').mockReturnValue(1200);
 const height=vi.spyOn(Element.prototype,'clientHeight','get').mockReturnValue(700);
 const element=document.createElement('div');document.body.append(element);
 const sent:ResearchOwnerIntent[]=[];let receive:((raw:unknown)=>void)|undefined;
 const mount=await mountResearchPanel(element,{send:m=>{sent.push(m);},subscribe:cb=>{receive=cb;return()=>{receive=undefined;};}});
 try{
  const mainId='7304eb65-955b-43c8-a852-2c95ff1a654d';
  const project:ResearchSnapshot={projectId,taskId:projectId,revision:3,taskTitle:'Research',locale:'en-US',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
   progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[{id:taskId,title:'Review paper',status:'running',taskRevision:'1',todoCounts:{done:0,total:1}}]}};
  receive!(wrap(project));
  await vi.waitFor(()=>expect(element.querySelector('[data-board-node="task:'+taskId+'"]')).not.toBeNull());
  const original=element.querySelector('[data-board-node="task:'+taskId+'"]');
  const coordinator={projectId,generation:'1',viewRevision:3,main:{conversationId:mainId,revision:'2',phase:'active',name:'Coordinator',title:'Main task',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
  receive!({version:1,type:'research.coordinator.offer',snapshot:coordinator});
  await vi.waitFor(()=>expect(element.querySelector('[data-board-node="coordinator:'+mainId+'"]')).not.toBeNull());
  expect(element.querySelector('[data-board-node="task:'+taskId+'"]')).toBe(original);
  expect(element.querySelector('textarea')).toBeNull();
  element.querySelector<HTMLButtonElement>('[data-board-node="coordinator:'+mainId+'"]')!.click();
  expect(sent.at(-1)).toMatchObject({type:'research.coordinator.select',conversationId:mainId,viewRevision:3});
  receive!({version:1,type:'research.coordinator.snapshot',snapshot:coordinator});
  await vi.waitFor(()=>expect(element.querySelector('lit-research-conversation')).not.toBeNull());
  expect(element.querySelector('lit-research-graph')).toBeNull();
 }finally{mount.destroy();element.remove();width.mockRestore();height.mockRestore();}
});
