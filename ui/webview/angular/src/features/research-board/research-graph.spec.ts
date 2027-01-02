import {TestBed} from '@angular/core/testing';
import {afterEach, describe, expect, it} from 'vitest';
import type {BoardGraphProjection} from '../../../../src/research-board-shell.js';
import {ResearchGraphStore,type BoardSelection} from './research-graph-store.js';
import {ResearchGraph} from './research-graph.js';

function projection(revision=1,canSelectTask=true):BoardGraphProjection {
  return {projectId:'project',generation:'1',revision,title:'研究组',partial:false,canSelectTask,coordinatorId:'coordinator:main',
    nodes:[
      {id:'coordinator:main',title:'研究协调',coordinator:{conversationId:'main',revision:'1',phase:'active',name:'协调',title:'研究协调',summary:'协调概要',todoCounts:{done:1,total:1},todos:[{id:'todo',title:'协调任务',status:'done'}],delegations:[],hasMoreDelegations:false}},
      {id:'task:a',title:'文献整理',task:{id:'a',title:'文献整理',status:'running',todoCounts:{done:0,total:1}}},
      {id:'task:b',title:'完成验证',task:{id:'b',title:'完成验证',status:'pending',todoCounts:{done:0,total:0},dependencies:['a'],blockedBy:['a']}},
    ],
    edges:[{id:'delegation-a',from:'coordinator:main',to:'task:a',kind:'delegation'},{id:'dependency-b',from:'task:a',to:'task:b',kind:'dependency'}],
  };
}
async function setup(){
  TestBed.configureTestingModule({imports:[ResearchGraph]});
  const fixture=TestBed.createComponent(ResearchGraph);
  const root:HTMLElement=fixture.nativeElement;
  Object.defineProperties(root,{clientWidth:{value:1200,configurable:true},clientHeight:{value:700,configurable:true}});
  fixture.componentRef.setInput('projection',projection());
  const selected:BoardSelection[]=[];
  fixture.componentInstance.selectedTask.subscribe(value=>selected.push(value));
  await fixture.whenStable();
  const store=fixture.debugElement.injector.get(ResearchGraphStore);
  const card=(id:string)=>root.querySelector<HTMLButtonElement>('[data-board-node="'+id+'"]')!;
  return {fixture,root,store,card,selected};
}
describe('research graph Angular projection',()=>{
  afterEach(()=>TestBed.resetTestingModule());
  it('uses the real routed topology, role cards, summary and checklist without invented statistics',async()=>{
    const {root,store,card}=await setup();
    const layout=store.layout()!;
    expect(layout.diagnostics.unroutedEdges).toEqual([]);
    expect(root.querySelectorAll('.research-board-edge')).toHaveLength(2);
    expect(root.querySelectorAll('.research-board-card')).toHaveLength(3);
    const main=card('coordinator:main');
    expect(main.querySelector('.role-coordinator')).not.toBeNull();
    expect(main.getAttribute('data-checklist-complete')).toBe('true');
    expect(main.querySelector('.research-board-ring text')?.textContent).toBe('1/1');
    expect(main.querySelector('.research-board-card-summary')?.textContent).toBe('协调概要');
    expect(root.querySelector('.research-board-card-metrics')).toBeNull();
    expect(card('task:b').querySelector('.research-board-card-taskline')?.textContent).toBe('等待：文献整理');
    expect(layout.nodes.find(n=>n.id==='coordinator:main')?.rank).toBe(-1);
  });
  it('preserves real card node identity and topology during polling and resize; suppresses stale selection',async()=>{
    const {fixture,root,card,store,selected}=await setup();
    const first=card('task:a'),layout=store.layout();
    fixture.componentRef.setInput('projection',projection(2,false));
    first.click();
    expect(selected).toEqual([]);
    await fixture.whenStable();
    expect(card('task:a')).toBe(first);
    expect(first.disabled).toBe(true);
    store.resize({width:800,height:400});
    await fixture.whenStable();
    expect(store.layout()).toBe(layout);
    card('coordinator:main').click();
    expect(selected).toEqual([{id:'main',kind:'coordinator'}]);
    expect(root.querySelectorAll('.research-board-card')).toHaveLength(3);
  });
  it('retires on a different project scope instead of leaking old cards',async()=>{
    const {fixture,root,card,selected}=await setup();
    const old=card('task:a');
    fixture.componentRef.setInput('projection',{...projection(2),projectId:'other'});
    old.click();
    expect(selected).toEqual([]);
    await fixture.whenStable();
    expect(root.querySelector('.research-board-card')).toBeNull();
    fixture.componentRef.setInput('projection',projection(3));
    await fixture.whenStable();
    expect(root.querySelector('.research-board-card')).toBeNull();
  });
  it('changes only viewport transform with zoom and drag; click is suppressed at pan end',async()=>{
    const {fixture,root,card,store,selected}=await setup();
    const transform=store.transform(),layout=store.layout();
    root.querySelector<HTMLButtonElement>('button[aria-label="放大"]')!.click();
    await fixture.whenStable();
    expect(store.transform()).not.toBe(transform);
    expect(store.layout()).toBe(layout);
    store.startPan(1,100,100);
    expect(store.movePan(1,101,101)).toBe(false);
    expect(store.movePan(1,160,120)).toBe(true);
    await fixture.whenStable();
    expect(root.classList.contains('board-panning')).toBe(true);
    store.releasePan(1,performance.now());
    await fixture.whenStable();
    expect(root.classList.contains('board-panning')).toBe(false);
    card('task:a').click();
    expect(selected).toEqual([]);
    root.querySelector<HTMLButtonElement>('button[aria-label="适应画布"]')!.click();
    await fixture.whenStable();
    expect(store.transform()).toBe(transform);
    expect(store.layout()).toBe(layout);
  });
});
