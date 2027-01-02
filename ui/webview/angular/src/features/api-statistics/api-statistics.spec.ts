import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {ApiStatisticsStore,projectApiStatistics,anchoredStatisticsPosition} from './api-statistics-store.js';
import {ApiStatisticsDialog} from './api-statistics-dialog.js';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import type {TaskHistorySnapshot,HistoryMetrics,CoordinatorHistoryTurn} from '../../../../src/coordinator-history-presentation.js';

const hour=3600000,t=Date.UTC(2026,11,31,8);
const metrics:HistoryMetrics={tokenBasis:'observed_model_calls',observedModelCalls:2,inputTotal:80,write:20,readCache:40,writeCache:0,rpm:4};
const turn=(endedMs:number,m?:HistoryMetrics,index=0):CoordinatorHistoryTurn=>({index,startedMs:endedMs-30000,endedMs,outcome:'completed',profileName:'actual',userText:'',assistantText:'',metrics:m});
function fixtures(){
 const snapshot:ResearchSnapshot={projectId:'p',taskId:'task',revision:19,taskTitle:'研究',status:'completed',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
  progress:{selection:'task',projectGeneration:'1',lastAttemptId:'attempt',projectTitle:'组',taskCounts:{done:1,total:1},todoCounts:{done:0,total:0},transcriptAvailable:true,attempts:[{id:'attempt',status:'completed',times:{}}]}};
 const history:TaskHistorySnapshot={projectId:'p',taskId:'task',generation:'1',viewRevision:19,attemptId:'attempt',claimRevision:'18',availability:'available',totalTurns:3,hasMore:true,
  turns:[turn(t-2*hour,metrics),turn(t,{...metrics,inputTotal:120,readCache:0,rpm:2},1)]};
 return {snapshot,history};
}
describe('real API usage chart projection',()=>{
 afterEach(()=>{TestBed.resetTestingModule();vi.restoreAllMocks();});
 it('anchors to last recorded completion, leaves gaps, preserves true zero and computes observed rates only',()=>{
  const {snapshot,history}=fixtures();TestBed.configureTestingModule({providers:[ApiStatisticsStore]});const store=TestBed.inject(ApiStatisticsStore);
  const projection=projectApiStatistics(snapshot,history);store.update(projection);
  expect(projection.tooltip).not.toContain('金额');expect(projection.compact[4]).toBe('TPM:—');
  const chart=store.graph()!;expect(chart.hits).toHaveLength(2);expect(chart.hits.at(-1)?.id).toBe(t);
  const output=chart.series.find(s=>s.key==='output')!;
  expect((output.path.match(/M/g)??[])).toHaveLength(2);expect(output.path).not.toContain('L');
  store.showBars(true);expect(store.graph()?.series.find(s=>s.key==='writeCache')?.points).toHaveLength(2);
  store.showRates(true);expect(store.graph()?.series.find(s=>s.key==='tpm')?.bars).toHaveLength(2);
  store.setRange('day');expect(store.graph()?.hits).toHaveLength(1);
  expect(store.hasMore()).toBe(true);
 });
 it('does not trace stale or unavailable histories from live counters; clamps dialog center to conversation visible bounds',()=>{
  const {snapshot,history}=fixtures();const live={...snapshot,stats:{read:100,write:20,currentTps:42}};
  const projection=projectApiStatistics(live,{...history,attemptId:'foreign'});
  expect(projection.turns).toEqual([]);expect(projection.compact[0]).toBe('输入:—');
  const english=projectApiStatistics(live,null,null,'en-US');expect(english.tooltip).toContain('Output:20');expect(english.tooltip).not.toContain('金额');expect(english.summaryRows.some(row=>row.label==='Read tokens')).toBe(true);
  TestBed.configureTestingModule({providers:[ApiStatisticsStore]});const store=TestBed.inject(ApiStatisticsStore);store.update(projection);
  expect(store.graph()).toBeUndefined();expect(store.summaryRows().length).toBeGreaterThan(0);
  expect(anchoredStatisticsPosition({left:400,right:1600,top:100,bottom:900},{width:590,height:530},{width:1800,height:1000})).toEqual({x:1000,y:500});
  expect(anchoredStatisticsPosition({left:0,right:100,top:0,bottom:80},{width:590,height:530},{width:1000,height:800})).toEqual({x:307,y:277});
 });
 it('uses the actual Angular modal, SVG controls, stable legend focus, hover and refresh availability',async()=>{
  const {snapshot,history}=fixtures();
  TestBed.configureTestingModule({imports:[ApiStatisticsDialog]});const fixture=TestBed.createComponent(ApiStatisticsDialog),root:HTMLElement=fixture.nativeElement;
  fixture.componentRef.setInput('projection',projectApiStatistics(snapshot,history));
  await fixture.whenStable();
  const dialog=root.querySelector<HTMLDialogElement>('dialog')!;
  Object.defineProperties(dialog,{showModal:{value:()=>{dialog.open=true;},configurable:true},close:{value:()=>{dialog.open=false;},configurable:true}});
  const pane=document.createElement('div');document.body.append(pane);
  vi.spyOn(pane,'getBoundingClientRect').mockReturnValue(new DOMRect(400,100,1200,800));
  vi.spyOn(dialog,'getBoundingClientRect').mockReturnValue(new DOMRect(0,0,590,530));
  const html=document.documentElement;vi.spyOn(html,'clientWidth','get').mockReturnValue(1800);vi.spyOn(html,'clientHeight','get').mockReturnValue(1000);
  const emitted:boolean[]=[];fixture.componentInstance.openChange.subscribe(value=>emitted.push(value));let refreshed=0;fixture.componentInstance.refresh.subscribe(()=>refreshed++);
  try{
   fixture.componentRef.setInput('pane',pane);fixture.componentRef.setInput('open',true);
   await fixture.whenStable();
   window.dispatchEvent(new Event('resize'));await fixture.whenStable();
   expect(dialog.open).toBe(true);expect(dialog.getAttribute('data-size')).toBe('statistics');expect(dialog.classList.contains('api-statistics')).toBe(true);
   expect(dialog.style.getPropertyValue('--lit-modal-center-x')).toBe('1000px');expect(dialog.style.getPropertyValue('--lit-modal-center-y')).toBe('500px');
   expect(root.querySelectorAll('.aps-hit')).toHaveLength(2);
   const hit=root.querySelector<SVGRectElement>('.aps-hit')!;hit.dispatchEvent(new Event('pointerenter'));await fixture.whenStable();
   expect(root.querySelector('.aps-point')?.textContent).toContain('输入 80');
   const legend=root.querySelector<HTMLButtonElement>('button[data-series="output"]')!;legend.focus();legend.click();await fixture.whenStable();
   expect(legend.getAttribute('aria-pressed')).toBe('false');expect(document.activeElement).toBe(legend);
   expect(root.querySelector('g[data-series="output"]')).toBeNull();
   expect(root.querySelector('button[aria-label="刷新统计"]')).toBeNull();
   fixture.componentRef.setInput('canRefresh',true);await fixture.whenStable();root.querySelector<HTMLButtonElement>('button[aria-label="刷新统计"]')!.click();expect(refreshed).toBe(1);
   const select=root.querySelector('select')!;select.value='day';select.dispatchEvent(new Event('change',{bubbles:true}));await fixture.whenStable();
   expect(root.querySelectorAll('.aps-hit')).toHaveLength(1);
   fixture.componentRef.setInput('projection',projectApiStatistics(snapshot,{...history,viewRevision:20}));
   await fixture.whenStable();expect(root.querySelector('.aps-empty')?.textContent).toContain('没有已报告');
   expect(dialog.open).toBe(true);
   dialog.dispatchEvent(new Event('cancel',{cancelable:true}));expect(emitted).toEqual([false]);
  }finally{fixture.componentRef.setInput('open',false);await fixture.whenStable();pane.remove();}
 });
});
