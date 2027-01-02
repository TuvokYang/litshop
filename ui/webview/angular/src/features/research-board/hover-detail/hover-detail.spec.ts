import {Component,signal} from '@angular/core';
import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {BoardHoverDetailComponent,BoardHoverAnchorDirective} from './hover-detail.component.js';
import type {BoardGraphProjection} from '../../../../../src/research-board-shell.js';
import type {TaskCardDetailLoader} from '../../../../../src/task-card-hover.js';
import type {TaskCardDetail,TaskCardDetailQuery} from '../../../../../src/task-card-details.js';

const project='11111111-1111-1111-1111-111111111111',task='22222222-2222-2222-2222-222222222222',other='33333333-3333-3333-3333-333333333333',main='44444444-4444-4444-4444-444444444444',todo='55555555-5555-5555-5555-555555555555';
const tid='task:'+task,oid='task:'+other,cid='coordinator:'+main;
function view(revision=5):BoardGraphProjection{
 return {projectId:project,generation:'1',revision,title:'研究',partial:false,canSelectTask:true,coordinatorId:cid,edges:[],nodes:[
 {id:tid,title:'检索',task:{id:task,title:'完整任务原文',permanentTitle:'检索',status:'completed',taskRevision:'3',todoCounts:{done:1,total:1},times:{startedMs:1000,endedMs:3000},effectiveWork:{coverage:'partial',measuredMs:0,observedIntervals:1,clockEpochs:1,agentTimeUnknown:true},execution:{coverage:'observed_only',startedAttempts:1,recordedAttempts:1,archivedPhysicalStarts:1,linkedPhysicalTurns:1,providerTurns:1,observedCallTurns:0,unreportedTurns:0,inputTotal:100,write:20,cacheHitPercent:25,distinctObservedToolCalls:0}}},
 {id:oid,title:'核验',task:{id:other,title:'核验',status:'pending',taskRevision:'2',todoCounts:{done:0,total:0}}},
 {id:cid,title:'协调',coordinator:{conversationId:main,revision:'2',phase:'active',name:'协调',title:'协调',summary:'研究摘要',todoCounts:{done:1,total:1},todos:[{id:todo,title:'真实协调任务',status:'done'}],delegations:[],hasMoreDelegations:false}},
 ]};
}
const detail=(q:TaskCardDetailQuery,partial=false):TaskCardDetail=>({...q,taskRevision:q.taskRevision!,total:partial?2:1,hasMore:partial,todos:[{id:todo,title:'<img src=x onerror=alert(1)>完整进度',status:'invalidated',startMs:1000,endMs:1200,invalidatedMs:1300,elapsedMs:200,rounds:0,toolCalls:0,reason:'被替代'}]});
@Component({standalone:true,imports:[BoardHoverDetailComponent,BoardHoverAnchorDirective],template:`
<button [litBoardHover]="hover" [hoverNodeId]="tid">child</button>
<button [litBoardHover]="hover" [hoverNodeId]="oid">other</button>
<button [litBoardHover]="hover" [hoverNodeId]="cid">main</button>
<lit-board-hover-detail #hover [projection]="projection()" [loadDetails]="loader()"/>
`})
class Harness{readonly tid=tid;readonly oid=oid;readonly cid=cid;readonly projection=signal(view());readonly loader=signal<TaskCardDetailLoader|undefined>(undefined);}
const sleep=(ms:number)=>new Promise<void>(resolve=>setTimeout(resolve,ms));
async function setup(loader?:TaskCardDetailLoader){
 const f=TestBed.createComponent(Harness);f.componentInstance.loader.set(loader);await f.whenStable();
 const root=f.nativeElement as HTMLElement,buttons=root.querySelectorAll('button');
 const event=(el:Element,name:string)=>el.dispatchEvent(new Event(name,{bubbles:false}));
 const panel=()=>root.querySelector<HTMLElement>('[role=tooltip]');
 return {f,buttons,event,panel};
}
describe('Angular board hover owner lifecycle',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('opens actual child details on pointer, measures existing metrics and preserves partial coverage',async()=>{
  const load=vi.fn(async(q:TaskCardDetailQuery)=>detail(q,true));const {f,buttons,event,panel}=await setup(load);
  event(buttons[0]!,'pointerenter');await sleep(250);await f.whenStable();
  expect(load).toHaveBeenCalledTimes(1);expect(load.mock.calls[0]![0]).toMatchObject({projectId:project,generation:'1',revision:5,taskId:task,taskRevision:'3'});
  expect(panel()?.textContent).toContain('完整任务原文');expect(panel()?.textContent).toContain('25.00%');expect(panel()?.textContent).toContain('已观测工作（部分） 0.00s');
  expect(panel()?.textContent).toContain('已读取记录 1/2');expect(panel()?.textContent).toContain('轮次 0');expect(panel()?.textContent).toContain('工具 0');expect(panel()?.textContent).toContain('被替代');
  expect(panel()?.querySelector('img')).toBeNull();expect(buttons[0]!.getAttribute('aria-describedby')).toBe(panel()?.id);
  event(buttons[0]!,'pointerleave');event(panel()!,'pointerenter');await sleep(170);await f.whenStable();expect(panel()).not.toBeNull();
  event(panel()!,'pointerleave');await sleep(170);await f.whenStable();expect(panel()).toBeNull();
 });
 it('shows coordinator real checklist without fetching a child or fabricating token statistics',async()=>{
  const load=vi.fn(async(q:TaskCardDetailQuery)=>detail(q));const {f,buttons,event,panel}=await setup(load);
  event(buttons[2]!,'focus');await sleep(250);await f.whenStable();expect(load).not.toHaveBeenCalled();expect(panel()?.textContent).toContain('真实协调任务');expect(panel()?.textContent).toContain('研究摘要');expect(panel()?.querySelector('.research-board-detail-metrics')).toBeNull();
  buttons[2]!.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));await f.whenStable();expect(panel()).toBeNull();expect(buttons[2]!.hasAttribute('aria-describedby')).toBe(false);
 });
 it('aborts superseded read and refuses late or wrong-owner responses',async()=>{
  let resolve!:(d:TaskCardDetail)=>void;let asked!:TaskCardDetailQuery;let requestedSignal!:AbortSignal;
  const loader:TaskCardDetailLoader=(q,s)=>{asked=q;requestedSignal=s;return new Promise(r=>resolve=r)};
  const {f,buttons,event,panel}=await setup(loader);event(buttons[0]!,'pointerenter');await sleep(250);
  f.componentInstance.projection.set(view(6));await f.whenStable();expect(requestedSignal.aborted).toBe(true);
  resolve(detail(asked));await f.whenStable();expect(panel()).toBeNull();
  f.componentInstance.loader.set(async(q)=>({...detail(q),taskId:other}));await f.whenStable();
  event(buttons[0]!,'focus');await sleep(250);await f.whenStable();
  expect(panel()?.textContent).toContain('无法读取具体进度');expect(panel()?.textContent).not.toContain('完整进度');
 });
 it('keeps truthful overview with no owner capability; pointerdown and viewport close',async()=>{
  const {f,buttons,event,panel}=await setup();
  event(buttons[1]!,'pointerenter');await sleep(250);await f.whenStable();expect(panel()?.textContent).toContain('未提供具体进度');expect(panel()?.querySelector('.research-board-detail-metrics')).toBeNull();
  event(buttons[1]!,'pointerdown');await f.whenStable();expect(panel()).toBeNull();
  event(buttons[0]!,'focus');await sleep(250);await f.whenStable();expect(panel()).not.toBeNull();
  window.dispatchEvent(new Event('resize'));await f.whenStable();expect(panel()).toBeNull();
 });
 it('changes load owner invalidating same revision and aborts on fixture destruction',async()=>{
  let requestSignal!:AbortSignal;const load:TaskCardDetailLoader=(_q,s)=>{requestSignal=s;return new Promise(()=>{})};
  const {f,buttons,event,panel}=await setup(load);event(buttons[0]!,'focus');await sleep(250);
  f.componentInstance.loader.set(async(q)=>detail(q));await f.whenStable();expect(requestSignal.aborted).toBe(true);expect(panel()).toBeNull();
  f.componentInstance.loader.set(load);await f.whenStable();event(buttons[0]!,'pointerenter');await sleep(250);f.destroy();expect(requestSignal.aborted).toBe(true);
 });
});
