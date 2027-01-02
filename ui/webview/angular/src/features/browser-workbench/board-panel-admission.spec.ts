import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it,vi} from 'vitest';
import {type ResearchSnapshot} from '../../../../src/contracts.js';
import {type BoardEventBatch} from '../../../../src/board-event-journal.js';
import {projectBoardProjection} from '../../../../src/board-projection.js';
import {EVENT_TRACK_DRIVER,EventTrackStore} from '../research-board/event-track/event-track-store';
import {BrowserWorkbenchStore} from './browser-workbench-store';
import {BoardPanelService} from './board-panel.service';

const project={id:'11111111-1111-4111-8111-111111111111',name:'研究',generation:'1'};
const task='22222222-2222-4222-8222-222222222222';
function snapshot(revision:number):ResearchSnapshot{return {projectId:project.id,taskId:project.id,revision,taskTitle:project.name,status:'pending',
 todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
 progress:{selection:'project',projectTitle:project.name,taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,canSelectTask:true,tasks:[{id:task,title:'实际任务',status:'pending',todoCounts:{done:0,total:1}}]}};}
function batch(after:number,high:number,revision:number):BoardEventBatch{return {projectId:project.id,generation:'1',revision,afterSequence:String(after),highWaterSequence:String(high),discardedThrough:'0',historyGap:false,events:[{sequence:String(high),timeMs:1700000000000+high,kind:1,taskId:task,taskStatus:1}]};}

describe('board owner read-only admission retry',()=>{
 afterEach(()=>{TestBed.resetTestingModule();vi.useRealTimers();});
 it('re-reads the same cursor after baseline and next receipt rejection, then admits each once',async()=>{
  // Controlled transport returns typed journal receipts; the actual board
  // projection, strict EventTrackStore decoder/cursor and panel timer run.
  vi.useFakeTimers();
  const first=batch(0,1,1),next=batch(1,2,2);
  let revision=1,visible=true;
  const reads:string[]=[];
  const owner={researchView:()=>visible?'board':'task',busy:()=>false,pollBoard:async()=>true,project:()=>project,
   projectSnapshot:()=>snapshot(revision),coordinator:()=>null,caps:()=>({researchProgressEvents:true}),locale:()=> 'zh-CN',
   boardEvents:async(cursor:string)=>{reads.push(cursor);return cursor==='0'?first:cursor==='1'?next:undefined;}};
  TestBed.configureTestingModule({providers:[BoardPanelService,EventTrackStore,{provide:BrowserWorkbenchStore,useValue:owner},
   {provide:EVENT_TRACK_DRIVER,useValue:{now:()=>0,requestFrame:()=>{throw Error('Reduced motion must not schedule a frame');},cancelFrame:()=>{}}}]});
  const panel=TestBed.inject(BoardPanelService),track=TestBed.inject(EventTrackStore);
  track.setViewport(650,true,'zh-CN');track.measure({height:120,plane:{left:100,top:500,width:780,height:120},metrics:{planeWidth:780,planeHeight:120,contentWidth:770,centerOffset:0,topOffset:0}});
  const admissions:{cursor:string;initialAnimation:boolean}[]=[];
  const motion=vi.fn(async()=>true);
  panel.start(projectBoardProjection(project,snapshot(1))!, (receipt,view,animate)=>{
   admissions.push({cursor:receipt.afterSequence,initialAnimation:animate});
   // First observation per receipt is rejected against a stale projection;
   // the second can be admitted by the real decoder, with exact same receipt.
   const count=admissions.filter(a=>a.cursor===receipt.afterSequence).length;
   return track.apply(receipt,count===1?{...view,revision:view.revision-1}:view,{animateEntrance:animate});
  },motion);
  await vi.advanceTimersByTimeAsync(0);
  expect(reads).toEqual(['0']);expect(panel.events()).toBeNull();expect(track.reservation().planeHeight).toBe(0);
  await vi.advanceTimersByTimeAsync(1200);
  expect(reads).toEqual(['0','0']);expect(panel.events()).toBe(first);expect(track.rows()).toHaveLength(1);
  revision=2;
  await vi.advanceTimersByTimeAsync(1200);
  expect(reads).toEqual(['0','0','1']);expect(panel.events()).toBe(first);expect(track.rows()).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(1200);
  expect(reads).toEqual(['0','0','1','1']);expect(panel.events()).toBe(next);
  expect(track.rows().map(r=>r.record.id)).toEqual(['scheduler:'+project.id+':1','scheduler:'+project.id+':2']);
  expect(admissions).toEqual([{cursor:'0',initialAnimation:true},{cursor:'0',initialAnimation:true},{cursor:'1',initialAnimation:false},{cursor:'1',initialAnimation:false}]);
  expect(motion).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1200);expect(reads.at(-1)).toBe('2');
  visible=false;const count=reads.length;await vi.advanceTimersByTimeAsync(12000);expect(reads).toHaveLength(count);
 });
});
