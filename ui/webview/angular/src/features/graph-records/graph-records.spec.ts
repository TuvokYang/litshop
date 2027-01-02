import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import type {GraphControlSummary,ProgressTaskRow,ResearchSnapshot} from '../../../../src/contracts.js';
import type {CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import type {BoardEventBatch,BoardSignal} from '../../../../src/board-event-journal.js';
import {GraphRecords} from './graph-records';
import {GraphRecordsStore} from './graph-records-store';

const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const projectId=id(1),A=id(2),B=id(3),attemptA=id(4),attemptB=id(5),mainId=id(6);
const control:GraphControlSummary={savedRevision:'8',savedGeneration:'3',savedGrant:true,topology:true,taskRules:false,roleTemplate:true,maxPins:4,childRoles:['executor','verifier'],
 pendingProposals:[{sequence:'9',sourceTurn:'2',baseRevision:'5',editCount:3,pinCount:1}]};
const rows:ProgressTaskRow[]=[{id:A,title:'Compute model',status:'completed',todoCounts:{done:1,total:1},taskRevision:'14',lastAttemptId:attemptA,graphPin:{projectGeneration:'3',graphRevision:'5'},actualAgent:{name:'Execution agent',role:'executor',graphRevision:'6'}},
 {id:B,title:'Verify results',status:'running',todoCounts:{done:0,total:1},dependencies:[A,id(10)],blockedBy:[A],taskRevision:'15',lastAttemptId:attemptB,graphPin:{projectGeneration:'2',graphRevision:'4'}}];
function snapshot(revision=20,overrides:Partial<ResearchSnapshot>={}):ResearchSnapshot{return {projectId,taskId:projectId,revision,locale:'en-US',taskTitle:'Research',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
 progress:{selection:'project',projectGeneration:'3',projectTitle:'Research',taskCounts:{done:1,total:3},todoCounts:{done:1,total:2},transcriptAvailable:false,tasks:rows,hasMoreTasks:true,graphControl:control},...overrides};}
const main:CoordinatorSnapshot={projectId,generation:'3',viewRevision:20,main:{conversationId:mainId,revision:'16',phase:'active',name:'Coordinator',title:'Coordinate',todoCounts:{done:0,total:0},todos:[],hasMoreDelegations:false,delegations:[{childTaskId:A,sourceConversationId:mainId,sequence:'5',createdMs:1000,targetRole:'executor'}]}};
const event:BoardSignal={eventId:id(7),sequence:'18',generation:'3',timeMs:1000,sourceTaskId:A,sourceTaskRevision:'14',sourceAttemptId:attemptA,targetTaskId:B,targetTaskRevision:'15',receiveAttemptId:attemptB,summary:'Actual signal',route:{outputPort:'results',inputSlot:'verify',graphRevision:'5',schemaKind:1,schemaVersion:1,sourceTurn:'2',protocol:'native'}};
const batch:BoardEventBatch={projectId,generation:'3',revision:20,afterSequence:'0',highWaterSequence:'20',discardedThrough:'0',historyGap:false,events:[],signals:[event]};
const make=()=>{TestBed.configureTestingModule({providers:[GraphRecordsStore]});return TestBed.inject(GraphRecordsStore);};
afterEach(()=>TestBed.resetTestingModule());
describe('Actual graph read projection',()=>{
 it('distinguishes saved records, pending proposals, pinned/actual revisions and loaded vs missing dependencies',()=>{
  const store=make();expect(store.bindSnapshot(snapshot(),main)).toBe(true);
  const v=store.view(),d=v.data!;
  expect(d.scopeRows).toContainEqual({label:'Authorization record',value:'Saved · active authorization confirmed only by host'});
  expect(d.scopeRows).toContainEqual({label:'Record revision',value:'v8'});
  expect(d.proposals[0]!.rows).toContainEqual({label:'Base revision',value:'v5'});
  expect(d.pins).toEqual([{key:A,title:'Compute model',label:'Pinned v5 / Actual v6'},{key:B,title:'Verify results',label:'Prior generation pin v4'}]);
  expect(d.dependencies[0]).toMatchObject({title:'Verify results',dependencies:['Compute model'],blockedBy:['Compute model'],unresolved:'Unloaded dependencies 1'});
  expect(d.delegates).toEqual([{key:'5',source:'Coordinate',target:'Compute model',role:'Executor'}]);
  expect(d.relationPartial).toBe(true);expect(d.signals).toHaveLength(0);expect(d.signalsReported).toBe(false);
  expect(store.open(v.exact)).toBe(true);expect(store.view().tab).toBe('proposals');expect(store.select(v.exact,'pins')).toBe(true);
  expect(store.bindSnapshot(snapshot(21),{...main,viewRevision:21})).toBe(true);
  expect(store.view().open).toBe(false);expect(store.select(v.exact,'scope')).toBe(false);expect(store.open(v.exact)).toBe(false);
  expect(store.bindSnapshot(snapshot(),main)).toBe(false);
 });
 it('does not turn historical grants into real auth, rejects malformed control, foreign/main mismatches and hidden rules',()=>{
  const store=make();const revoked={savedGrant:false,topology:false,taskRules:false,roleTemplate:false,childRoles:[],pendingProposals:[],savedRevision:'8',savedGeneration:'3'};
  expect(store.bindSnapshot(snapshot(20,{progress:{...snapshot().progress!,graphControl:revoked}}))).toBe(true);
  expect(store.view().data!.scopeRows).toContainEqual({label:'Authorization record',value:'Revoked'});
  expect(store.bindSnapshot(snapshot(21,{progress:{...snapshot().progress!,graphControl:{...control,savedGeneration:'4'}}}))).toBe(false);
  expect(store.bindSnapshot(snapshot(21),{...main,viewRevision:20})).toBe(false);
  expect(store.bindSnapshot(snapshot(21,{progress:{...snapshot().progress!,graphControl:{...control,rolePrompt:'private'} as GraphControlSummary}}))).toBe(false);
  expect(store.bindSnapshot(snapshot(21,{progress:{...snapshot().progress!,graphControl:{...control,savedGeneration:'2'}}}))).toBe(true);
  expect(store.view().data!.scopeRows).toContainEqual({label:'Authorization record',value:'Prior generation record'});
  expect(store.bindSnapshot(snapshot(22,{progress:{...snapshot().progress!,graphControl:undefined}}))).toBe(true);
  expect(store.view().visible).toBe(false);
 });
 it('shows observed port routes rather than inferred live topology; exact scope and event integrity are enforced',()=>{
  const store=make();store.bindSnapshot(snapshot(),main);
  expect(store.admitBoardEvents({...batch,generation:'4'})).toBe(false);
  expect(store.admitBoardEvents({...batch,revision:19})).toBe(false);
  expect(store.admitBoardEvents(batch)).toBe(true);
  expect(store.view().data!.signals[0]).toMatchObject({source:'Compute model',target:'Verify results',route:'results → verify',revision:'v5'});
  expect(store.admitBoardEvents(batch)).toBe(true);expect(store.view().data!.signals).toHaveLength(1);expect(store.view().data!.signalsPartial).toBe(false);
  expect(store.admitBoardEvents({...batch,signals:[{...event,route:{...event.route,inputSlot:'altered'}}]})).toBe(false);
  const historical={...event,eventId:id(8),sequence:'21',sourceAttemptId:id(30),targetTaskRevision:'16',receiveAttemptId:id(31)};
  expect(store.admitBoardEvents({...batch,afterSequence:'20',highWaterSequence:'21',signals:[historical]})).toBe(true);
  expect(store.view().data!.signals[1]).toMatchObject({source:'Historical sender',target:'Historical recipient'});
  expect(store.bindSnapshot(snapshot(21))).toBe(true);expect(store.view().data!.signals).toHaveLength(0);expect(store.admitBoardEvents(batch)).toBe(false);
 });
});
describe('Actual Angular graph records modal',()=>{
 it('uses the native modal lifecycle and actual tabs/relations, renders no raw task/graph IDs or mutation controls',async()=>{
  TestBed.configureTestingModule({imports:[GraphRecords]});
  const fixture=TestBed.createComponent(GraphRecords),root:HTMLElement=fixture.nativeElement;
  fixture.componentRef.setInput('snapshot',snapshot());fixture.componentRef.setInput('coordinator',main);fixture.componentRef.setInput('eventBatch',batch);
  fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  const dialog=root.querySelector<HTMLDialogElement>('dialog')!;
  if(typeof dialog.showModal!=='function')Object.defineProperty(dialog,'showModal',{configurable:true,value:()=>{dialog.open=true;}});
  if(typeof dialog.close!=='function')Object.defineProperty(dialog,'close',{configurable:true,value:()=>{dialog.open=false;dialog.dispatchEvent(new Event('close'));}});
  root.querySelector<HTMLButtonElement>('button[aria-label="Research graph records"]')!.click();fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(dialog.open).toBe(true);expect(dialog.textContent).toContain('Base revision');expect(dialog.textContent).not.toContain(A);
  const tab=(label:string)=>[...dialog.querySelectorAll<HTMLButtonElement>('button[role="tab"]')].find(b=>b.textContent===label)!;
  tab('Pinned versions').click();fixture.detectChanges();expect(dialog.textContent).toContain('Pinned v5 / Actual v6');
  tab('Dependencies and signals').click();fixture.detectChanges();
  expect(dialog.textContent).toContain('Compute model');expect(dialog.textContent).toContain('Unloaded dependencies 1');expect(dialog.textContent).toContain('results → verify');
  expect(dialog.textContent).toContain('not the current graph configuration');expect(dialog.textContent).not.toContain(event.eventId);
  expect([...dialog.querySelectorAll('button')].map(b=>b.textContent).join(' ')).not.toMatch(/Apply|Approve|Revoke/);
  fixture.componentRef.setInput('snapshot',snapshot(21));fixture.componentRef.setInput('coordinator',null);fixture.componentRef.setInput('eventBatch',null);fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
  expect(dialog.open).toBe(false);
 });
});
