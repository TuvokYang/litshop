import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {projectBoardProjection,type BoardGraphProjection} from '../../../../../src/board-projection.js';
import type {ResearchSnapshot} from '../../../../../src/contracts.js';
import {BoardTaskHistory} from './board-task-history';
import {BoardTaskHistoryStore,projectBoardHistory} from './board-task-history-store';
import type {BoardSelection} from '../research-graph-store.js';
import {mountResearchPanel} from '../../research-panel/mount-research-panel';
import type {ResearchOwnerIntent} from '../../research-panel/research-owner';

const projectId='7304eb65-955b-43c8-a852-2c95ff1a654a',terminalId='7304eb65-955b-43c8-a852-2c95ff1a654b',activeId='7304eb65-955b-43c8-a852-2c95ff1a654c',mainId='7304eb65-955b-43c8-a852-2c95ff1a654d',extraId='7304eb65-955b-43c8-a852-2c95ff1a654e';
function snapshot(revision=1,select=true,extra=false):ResearchSnapshot{
 return {projectId,taskId:projectId,revision,taskTitle:'Research',locale:'zh-CN',status:'pending',todos:[],messages:[],
  canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
  progress:{selection:'project',projectTitle:'Research',projectGeneration:'1',taskCounts:{done:1,total:extra?3:2},todoCounts:{done:0,total:0},transcriptAvailable:false,canSelectTask:select,tasks:[
   {id:terminalId,title:'完整的归档任务原文',permanentTitle:'归档验证',status:'completed',taskRevision:'1',todoCounts:{done:0,total:0},times:{createdMs:1700000000000,endedMs:1700000300000}},
   {id:activeId,title:'正在研究',status:'running',taskRevision:'2',todoCounts:{done:0,total:0},times:{createdMs:1700000200000}},
   ...(extra?[{id:extraId,title:'新任务',status:'pending' as const,taskRevision:'1',todoCounts:{done:0,total:0},times:{createdMs:1700000400000}}]:[])
  ]}};
}
const main=(revision:number)=>({projectId,generation:'1',viewRevision:revision,main:{conversationId:mainId,revision:'1',phase:'closed' as const,name:'Coordinator',title:'研究协调',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}});
function view(revision=1,select=true,extra=false):BoardGraphProjection{
 return projectBoardProjection({id:projectId,generation:'1',name:'Research'},snapshot(revision,select,extra),main(revision))!;
}
const names=(root:HTMLElement)=>Array.from(root.querySelectorAll('.research-board-history-name')).map(n=>n.textContent?.trim());
const button=(root:HTMLElement,title:string)=>Array.from(root.querySelectorAll<HTMLButtonElement>('.research-board-history-row')).find(row=>row.querySelector('.research-board-history-name')?.textContent?.trim()===title)!;

describe('actual board task chronology',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('sorts actual creation time descending, uses permanent title, keeps terminal rows and unknown coordinator at end',()=>{
  const rows=projectBoardHistory(view(),'zh-CN');
  expect(rows.map(r=>r.title)).toEqual(['正在研究','归档验证','研究协调']);
  expect(rows[1]).toMatchObject({target:{id:terminalId,kind:'task'},status:'completed',disabled:false,createdIso:new Date(1700000000000).toISOString()});
  expect(rows[1]!.tooltip).toContain('结束：');expect(rows[1]!.tooltip).not.toContain(terminalId);
  expect(rows[2]).toMatchObject({target:{kind:'coordinator',id:mainId},status:'closed',createdLabel:'—',icon:'icons/agent-coordinator.svg'});
  expect(rows[2]?.createdIso).toBeUndefined();expect(rows[2]!.tooltip).not.toContain('结束：');
  // Actual invalidation is labelled separately, not fabricated as an end.
  const invalidated=view();invalidated.nodes=invalidated.nodes.map(n=>n.task&&n.task.id===activeId?{id:n.id,title:n.title,task:{...n.task,status:'invalidated',times:{invalidatedMs:1700000500000}}}:n);
  const invalidatedRow=projectBoardHistory(invalidated,'zh-CN').find(r=>r.target.id===activeId)!;
  expect(invalidatedRow.createdLabel).toBe('—');expect(invalidatedRow.tooltip).toContain('失效：');expect(invalidatedRow.tooltip).not.toContain('结束：');
 });
 it('only emits current exact task or coordinator selection, never grants live actions or revives a stale scope',()=>{
  const store=new BoardTaskHistoryStore(),first=view();
  store.update(first,'zh-CN');const old=store.rows()[1]!;
  expect(store.select(old,first)).toEqual({kind:'task',id:terminalId});
  const next=view(2,false);store.update(next,'zh-CN');
  expect(store.select(old,first)).toBeUndefined();
  expect(store.select(store.rows()[1]!,next)).toBeUndefined();
  expect(store.select(store.rows()[2]!,next)).toEqual({kind:'coordinator',id:mainId});
  const stale=view(1,true);store.update(stale,'zh-CN');
  expect(store.select(store.rows()[1]!,stale)).toBeUndefined();
  store.update({...view(3),generation:'2'},'zh-CN');
  expect(store.visible()).toBe(false);expect(store.rows()).toHaveLength(0);
  store.update(view(4),'zh-CN');expect(store.visible()).toBe(false);
 });
 it('renders stable whole-row buttons with exact order, invalidates stale click and retains focused row and scroll on poll',async()=>{
  TestBed.configureTestingModule({imports:[BoardTaskHistory]});
  const fixture=TestBed.createComponent(BoardTaskHistory),root:HTMLElement=fixture.nativeElement;
  const selected:BoardSelection[]=[];fixture.componentInstance.selectedTask.subscribe(v=>selected.push(v));
  fixture.componentRef.setInput('projection',view());await fixture.whenStable();
  const retained=button(root,'归档验证'),list=root.querySelector<HTMLElement>('.research-board-history-list')!;
  expect(names(root)).toEqual(['正在研究','归档验证','研究协调']);
  expect(retained.querySelector('time')?.getAttribute('datetime')).toBe(new Date(1700000000000).toISOString());
  retained.focus();list.scrollTop=32;
  fixture.componentRef.setInput('projection',view(2,true,true));retained.click();
  expect(selected).toEqual([]);
  await fixture.whenStable();
  expect(names(root)).toEqual(['新任务','正在研究','归档验证','研究协调']);
  expect(button(root,'归档验证')).toBe(retained);expect(document.activeElement).toBe(retained);expect(list.scrollTop).toBe(32);
  retained.click();expect(selected).toEqual([{kind:'task',id:terminalId}]);
  fixture.componentRef.setInput('projection',view(3,false,true));await fixture.whenStable();
  expect(retained.disabled).toBe(true);retained.click();expect(selected).toHaveLength(1);
  button(root,'研究协调').click();expect(selected.at(-1)).toEqual({kind:'coordinator',id:mainId});
  fixture.componentRef.setInput('projection',{...view(4),generation:'2'});await fixture.whenStable();
  expect(root.querySelectorAll('.research-board-history-row')).toHaveLength(0);
 });
 it('actual Angular shared owner board uses history route for a completed task without issuing any live command',async()=>{
  const width=vi.spyOn(Element.prototype,'clientWidth','get').mockReturnValue(1200),height=vi.spyOn(Element.prototype,'clientHeight','get').mockReturnValue(700);
  const element=document.createElement('div');document.body.append(element);
  const sent:ResearchOwnerIntent[]=[];let receive:((value:unknown)=>void)|undefined;
  const mount=await mountResearchPanel(element,{send:value=>{sent.push(value);},subscribe:fn=>{receive=fn;return()=>{receive=undefined;};}});
  try{
   receive!({version:1,type:'research.snapshot',snapshot:snapshot(3)});
   await vi.waitFor(()=>expect(element.querySelector('lit-board-task-history')).not.toBeNull());
   const history=element.querySelector<HTMLElement>('lit-board-task-history')!;
   expect(element.querySelector('lit-research-graph')).not.toBeNull();
   expect(names(history)).toEqual(['正在研究','归档验证']);
   button(history,'归档验证').click();
   expect(sent.at(-1)).toMatchObject({version:1,type:'research.intent',projectId,taskId:projectId,expectedRevision:3,command:{kind:'select_task',taskId:terminalId}});
   expect(sent.every(m=>m.type==='research.ready'||m.type==='research.intent'&&m.command.kind==='select_task')).toBe(true);
  }finally{mount.destroy();element.remove();width.mockRestore();height.mockRestore();}
 });
});
