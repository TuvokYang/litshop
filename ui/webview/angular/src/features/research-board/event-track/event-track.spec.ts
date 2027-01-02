import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import type {BoardGraphProjection} from '../../../../../src/board-projection.js';
import type {BoardEventBatch,BoardStreamRecord} from '../../../../../src/board-event-journal.js';
import type {ActualSource,FrameDriver} from '../../../../../src/two-phase-conveyor.js';
import {RESERVE_MS,ROLL_MS} from '../../../../../src/two-phase-conveyor.js';
import {EVENT_TRACK_DRIVER,EVENT_TRACK_SOURCE,EventTrackStore} from './event-track-store.js';

const project='11111111-1111-4111-8111-111111111111',task='22222222-2222-4222-8222-222222222222';
function view(revision:number):BoardGraphProjection{return {projectId:project,generation:'1',revision,title:'研究',nodes:[{id:'task:'+task,title:'真实任务',task:{id:task,title:'真实任务',status:'pending',todoCounts:{done:0,total:1}}}],edges:[],partial:false,canSelectTask:true};}
function batch(after:number,high:number,revision:number,discarded=0):BoardEventBatch{
 return {projectId:project,generation:'1',revision,afterSequence:String(after),highWaterSequence:String(high),discardedThrough:String(discarded),historyGap:discarded>after,events:Array.from({length:Math.max(0,high-Math.max(after,discarded))},(_,i)=>({sequence:String(Math.max(after,discarded)+i+1),timeMs:1700000000000+i,kind:1,taskId:task,taskStatus:1}))};
}
class Clock implements FrameDriver{
 time=0;private counter=0;private queue=new Map<number,(now:number)=>void>();
 now(){return this.time;}
 requestFrame(fn:(now:number)=>void){const id=++this.counter;this.queue.set(id,fn);return id;}
 cancelFrame(id:number){this.queue.delete(id);}
 async step(ms:number){this.time+=ms;const ready=[...this.queue.values()];this.queue.clear();for(const callback of ready)callback(this.time);await Promise.resolve();await Promise.resolve();}
}
const measured={height:120,plane:{left:100,top:500,width:780,height:120},metrics:{planeWidth:780,planeHeight:120,contentWidth:770,centerOffset:0,topOffset:0}};
function setup(reduced=false,liveSource=true){
 const clock=new Clock();
 const origin=(r:BoardStreamRecord):ActualSource|undefined=>liveSource?{eventKey:r.id,card:{left:200,top:80,width:256,height:176},graph:{left:0,top:0,width:1000,height:480},viewport:{left:0,top:0,width:1200,height:900}}:undefined;
 TestBed.configureTestingModule({providers:[EventTrackStore,{provide:EVENT_TRACK_DRIVER,useValue:clock},{provide:EVENT_TRACK_SOURCE,useValue:origin}]});
 const store=TestBed.inject(EventTrackStore);store.setViewport(650,reduced,'zh-CN');store.measure(measured);
 return {store,clock};
}
function rowBounds(store:EventTrackStore){
 const normal=store.rows().filter(r=>!r.drop).map(r=>({top:parseFloat(r.style['--stream-row-top']!)-store.scrollTop(),height:parseFloat(r.style['--stream-row-height']!)}));
 for(let i=0;i<normal.length;i++){const row=normal[i]!;expect(row.top).toBeGreaterThanOrEqual(-.001);expect(row.top+row.height).toBeLessThanOrEqual(120.001);if(i)expect(row.top+.001).toBeGreaterThanOrEqual(normal[i-1]!.top+normal[i-1]!.height);}
}
describe('actual event-track receipts and continuous geometry',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('reserves an empty track within the 20% limit before revealing actual records',async()=>{
  const {store,clock}=setup();
  expect(store.apply(batch(0,5,1),view(1))).toBe(true);
  expect(store.rows()).toHaveLength(0);
  await clock.step(RESERVE_MS/2);
  expect(store.reservation().empty).toBe(true);expect(store.reservation().planeHeight).toBeLessThan(130);
  expect(store.rows()).toHaveLength(0);
  await clock.step(RESERVE_MS/2);
  expect(store.reservation().planeHeight).toBe(126);expect(store.reservation().phase).toBe('ready');
  expect(store.rows()).toHaveLength(5);expect(store.rows().at(-1)?.record.id).toBe('scheduler:'+project+':5');rowBounds(store);
 });
 it('moves the same receipt from a real card to the unfolding front slot, preserving order and bounds',async()=>{
  const {store,clock}=setup();store.apply(batch(0,5,1),view(1));await clock.step(RESERVE_MS);
  const initialTop=store.rows().find(r=>r.record.id.endsWith(':5'))?.style['--stream-row-top'];
  expect(store.apply(batch(5,6,2),view(2))).toBe(true);
  const key='scheduler:'+project+':6';
  const start=store.rows().find(r=>r.record.id===key);expect(start?.drop).toBe(true);
  await clock.step(ROLL_MS*.3);
  expect(store.rows().find(r=>r.record.id===key)?.phase).toBe('fall');
  expect(store.rows().find(r=>r.record.id.endsWith(':5'))?.style['--stream-row-top']).not.toBe(initialTop);rowBounds(store);
  await clock.step(ROLL_MS*.5);
  expect(store.rows().filter(r=>r.record.id===key)).toHaveLength(1);
  expect(store.rows().find(r=>r.record.id===key)?.phase).toBe('unfold');rowBounds(store);
  await clock.step(ROLL_MS*.2);
  expect(store.rows().at(-1)?.record.id).toBe(key);expect(store.rows().at(-1)?.drop).toBe(false);rowBounds(store);
 });
 it('does not animate an invented card source and uses the exact diagonal scroll geometry',async()=>{
  const {store,clock}=setup(false,false);store.apply(batch(0,8,1),view(1));await clock.step(RESERVE_MS);
  store.apply(batch(8,9,2),view(2));await clock.step(ROLL_MS/2);
  expect(store.rows().some(row=>row.drop)).toBe(false);
  await clock.step(ROLL_MS/2);
  const rail=store.rail()!;expect(rail.end.x).toBeGreaterThan(rail.start.x);
  expect(rail.end.y).toBeGreaterThan(rail.start.y);
  expect(store.startRail(3,rail.start,false)).toBe(true);expect(store.scrollTop()).toBe(0);
  expect(store.moveRail(3,rail.end)).toBe(true);expect(store.scrollTop()).toBe(rail.maximum);store.releaseRail(3);
  rowBounds(store);
 });
 it('leaves a rejected initial baseline unreserved and admits its exact receipt when the projection becomes current',async()=>{
  const {store,clock}=setup();
  const first=batch(0,2,2);
  expect(store.apply(first,view(1),{animateEntrance:true})).toBe(false);
  expect(store.reservation().planeHeight).toBe(0);expect(store.rows()).toHaveLength(0);
  await clock.step(RESERVE_MS);expect(store.reservation().planeHeight).toBe(0);
  expect(store.apply(first,view(2))).toBe(true);await clock.step(RESERVE_MS);
  const keys=['scheduler:'+project+':1','scheduler:'+project+':2'];
  expect(store.rows().map(r=>r.record.id)).toEqual(keys);
  expect(store.apply(first,view(2))).toBe(false);expect(store.rows().map(r=>r.record.id)).toEqual(keys);
  expect(store.apply(batch(2,3,3),view(3))).toBe(true);await clock.step(ROLL_MS);
  expect(store.rows().map(r=>r.record.id)).toEqual([...keys,'scheduler:'+project+':3']);
 });
 it('rejects an unadmitted next batch without changing rows or motion and accepts the exact corrected authority',async()=>{
  const {store,clock}=setup();
  expect(store.apply(batch(0,2,1),view(1))).toBe(true);await clock.step(RESERVE_MS);
  const before=store.rows(),next=batch(2,3,2);
  expect(store.apply(next,view(1))).toBe(false);expect(store.rows()).toBe(before);
  await clock.step(ROLL_MS);expect(store.rows()).toBe(before);
  expect(store.apply(next,view(2))).toBe(true);await clock.step(ROLL_MS);
  const keys=store.rows().map(r=>r.record.id);
  expect(keys).toEqual(['scheduler:'+project+':1','scheduler:'+project+':2','scheduler:'+project+':3']);
  expect(store.apply(next,view(2))).toBe(false);expect(store.rows().map(r=>r.record.id)).toEqual(keys);
 });
 it('rejects a conflicting retained signal receipt without admitting the rest of its batch or poisoning its cursor',()=>{
  const {store}=setup(true);
  const target='33333333-3333-4333-8333-333333333333',attempt='44444444-4444-4444-8444-444444444444',eventId='55555555-5555-4555-8555-555555555555';
  const signal={eventId,sequence:'4',generation:'1',timeMs:1700000000000,sourceTaskId:task,sourceTaskRevision:'2',sourceAttemptId:attempt,targetTaskId:target,targetTaskRevision:'2',summary:'真实实验结果',route:{outputPort:'results',inputSlot:'verify',graphRevision:'1',schemaKind:1,schemaVersion:1,sourceTurn:'2',protocol:'native' as const}};
  const first={...batch(0,4,1),events:[],signals:[signal]};
  expect(store.apply(first,view(1))).toBe(true);
  const oldRows=store.rows();
  const followup=batch(4,6,2);
  const conflict={...followup,events:[followup.events[0]!],signals:[{...signal,sequence:'6',summary:'不同结果'}]};
  expect(store.apply(conflict,view(2))).toBe(false);expect(store.rows()).toBe(oldRows);
  const accepted={...followup,events:[followup.events[0]!],signals:[{...signal,sequence:'6',eventId:'66666666-6666-4666-8666-666666666666'}]};
  expect(store.apply(accepted,view(2))).toBe(true);
  expect(store.rows().map(r=>r.record.id)).toEqual(['signal:'+eventId,'scheduler:'+project+':5','signal:66666666-6666-4666-8666-666666666666']);
 });
 it('fails on invalid cursor/scope and restores a genuine history gap without synthetic rows or live entrance',()=>{
  const {store}=setup(true);expect(store.apply(batch(0,2,1),view(1))).toBe(true);
  expect(store.apply(batch(0,3,2),view(2))).toBe(false);
  expect(store.apply(batch(2,4,2),{...view(2),generation:'2'})).toBe(false);
  expect(store.rows()).toHaveLength(0);
  // A changed project/generation permanently retires the old presentation.
  expect(store.apply(batch(2,7,3,5),view(3))).toBe(false);
 });
 it('retains only returned gap records and refuses replay or invented history',()=>{
  const {store}=setup(true);store.apply(batch(0,2,1),view(1));
  expect(store.apply(batch(2,7,2,5),view(2),{animateEntrance:true})).toBe(true);
  expect(store.historyGap()).toBe(true);
  expect(store.rows().map(r=>r.record.id)).toEqual(['scheduler:'+project+':6','scheduler:'+project+':7']);
  expect(store.rows().some(r=>r.drop)).toBe(false);
  expect(store.apply(batch(2,7,2,5),view(2))).toBe(false);
 });
});

describe('Angular event track DOM',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('renders the exact baseline with stable row DOM identities while subsequent real records enter',async()=>{
  const {EventTrack}=await import('./event-track.js');
  const clock=new Clock();
  TestBed.configureTestingModule({imports:[EventTrack],providers:[{provide:EVENT_TRACK_DRIVER,useValue:clock}]});
  const fixture=TestBed.createComponent(EventTrack),root:HTMLElement=fixture.nativeElement;
  fixture.componentRef.setInput('availableHeight',650);
  fixture.componentRef.setInput('reducedMotion',true);
  await fixture.whenStable();
  const plane=root.querySelector<HTMLElement>('.research-board-log')!,track=root.querySelector<HTMLElement>('.projected-conveyor')!;
  // jsdom has no layout; supply verified geometry to exercise the actual
  // Angular template and stable keys without claiming browser acceptance.
  const rect=(left:number,top:number,width:number,height:number)=>new DOMRect(left,top,width,height);
  plane.getBoundingClientRect=()=>rect(100,500,780,126);
  track.getBoundingClientRect=()=>rect(105,500,770,120);
  Object.defineProperties(track,{clientWidth:{value:770,configurable:true},clientHeight:{value:120,configurable:true}});
  plane.style.paddingBottom='6px';
  track.style.paddingLeft='0px';track.style.paddingRight='0px';
  const store=fixture.debugElement.injector.get(EventTrackStore);
  store.measure(measured);
  expect(fixture.componentInstance.applyBatch(batch(0,2,1),view(1))).toBe(true);
  await fixture.whenStable();
  const key='scheduler:'+project+':2',node=root.querySelector('[data-event-key="'+key+'"]');
  expect(node?.textContent).toContain('创建任务');
  expect(root.querySelectorAll('[data-event-key]')).toHaveLength(2);
  expect(fixture.componentInstance.applyBatch(batch(2,3,2),view(2))).toBe(true);
  await fixture.whenStable();
  expect(root.querySelector('[data-event-key="'+key+'"]')).toBe(node);
  expect(root.querySelectorAll('[data-event-key]')).toHaveLength(3);
 });
});

describe('event track owner interruption',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('keyboard interrupts pending wheel and wrong pointer cannot move a real rail',async()=>{
  const {store,clock}=setup();
  expect(store.apply(batch(0,12,1),view(1))).toBe(true);await clock.step(RESERVE_MS);
  store.ownerScroll(48);expect(store.scrollTop()).toBe(48);
  expect(store.wheel(60,0)).toBe(true);await clock.step(130);
  expect(store.scrollTop()).toBeGreaterThan(48);expect(store.scrollTop()).toBeLessThan(108);
  expect(store.key('Escape',false)).toBe(false);
  expect(store.key('Home',false)).toBe(true);expect(store.scrollTop()).toBe(0);
  await clock.step(260);expect(store.scrollTop()).toBe(0);
  const rail=store.rail()!;expect(store.startRail(7,rail.start,false)).toBe(true);
  expect(store.moveRail(8,rail.end)).toBe(false);expect(store.releaseRail(8)).toBe(false);expect(store.scrollTop()).toBe(0);expect(store.dragging()).toBe(true);
  expect(store.moveRail(7,rail.end)).toBe(true);expect(store.scrollTop()).toBe(rail.maximum);
  expect(store.releaseRail(7)).toBe(true);expect(store.dragging()).toBe(false);
  expect(store.key('ArrowUp',false)).toBe(true);expect(store.scrollTop()).toBeLessThan(rail.maximum);
  expect(store.key('End',false)).toBe(true);expect(store.scrollTop()).toBe(rail.maximum);
  const before=store.scrollTop();expect(store.moveRail(7,rail.start)).toBe(false);expect(store.scrollTop()).toBe(before);
 });
});
