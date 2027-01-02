import {TestBed} from '@angular/core/testing';
import {Component} from '@angular/core';
import {afterEach,describe,expect,it,vi} from 'vitest';
import type {CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import type {HandoffRow,HandoffHistory,HandoffDetail} from '../../../../src/handoff-presentation.js';
import type {EvidenceQuery,ReferenceEvidence,ClaimEvidence} from '../../../../src/research-evidence-presentation.js';
import {HandoffEvidenceStore,HANDOFF_EVIDENCE_PORT,type HandoffEvidenceIntent} from './handoff-evidence-store';
import {HandoffCards} from './handoff-cards';
import {ResearchEvidence} from './research-evidence';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const projectId=id(1),source={kind:'task' as const,id:id(2),title:'Research evidence',role:'researcher' as const,location:'exact' as const},target={kind:'task' as const,id:id(3),title:'Verify experiment',role:'verifier' as const,location:'exact' as const};
const base={projectId,generation:'3',viewRevision:34};
const row:HandoffRow={eventId:id(4),sequence:'10',revision:'11',generation:'3',source,target,direction:'outgoing',kind:'verification',state:'api_admitted',summary:'Only verified evidence was passed',createdMs:1700000000000,updatedMs:1700000001000,attempts:1,referenceCount:1,artifactCount:1,todoCount:1};
const participant=(v:{kind:'task'|'coordinator';id:string})=>({kind:v.kind,id:v.id});
const history=(r:HandoffRow=row,from:{kind:'task'|'coordinator';id:string}=source):HandoffHistory=>({...base,participant:participant(from),rows:[r],hasMore:false});
const detail:HandoffDetail={...base,participant:participant(source),eventId:row.eventId,references:[{status:'attached',doi:'10.1000/example',page:3}],artifacts:['results/table.csv'],todoCount:1,verification:{category:'experiment_reproduction',outcome:'supported',summary:'Validated report',referenceCount:1,artifactCount:1}};
const page=(taskId=source.id,revision=34,canReadEvidence=false):ResearchSnapshot=>({
  projectId,taskId,revision,taskTitle:'Research',locale:'en-US',status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],
  progress:{selection:taskId===projectId?'project':'task',projectTitle:'Research',taskCounts:{done:0,total:2},todoCounts:{done:0,total:1},transcriptAvailable:false,projectGeneration:'3',...(canReadEvidence?{canReadEvidence:true}:{})}
});
const pushHistory=(store:HandoffEvidenceStore,h=history())=>store.receive({version:1,type:'research.handoff-history.snapshot',history:h});
const reference:ReferenceEvidence={referenceId:id(5),referenceGeneration:'2',unitId:id(6),unitRevision:'2',title:'Original Reference',doi:'10.1234/fixture',association:'attached_exact',verification:{unitRevision:'2',bibliography:'metadata_match',original:'not_established',officialReceipts:1,htmlOriginals:0},claimCount:2};
const claim:ClaimEvidence={sequence:'5',revision:'7',projectGeneration:'3',referenceId:id(5),unitId:id(6),unitRevision:'2',sourceTitle:'Original Reference',sourceDoi:'10.1234/fixture',locator:{kind:'pdf',attachmentVersion:'1',page:3},sourceAvailability:'current_exact_manifest',claimPreview:'Measured value was 42',state:'assessed',grade:'supported',reasonPreview:'Actual recorded assessment',observedTurn:'2'};
const evidenceQuery=(selection:EvidenceQuery['selection']='references',offset=0):EvidenceQuery=>({...base,selection,offset});
afterEach(()=>{TestBed.resetTestingModule();vi.useRealTimers();});
function setup(){
 const sent:HandoffEvidenceIntent[]=[];
 TestBed.configureTestingModule({providers:[HandoffEvidenceStore,{provide:HANDOFF_EVIDENCE_PORT,useValue:{send:(m:HandoffEvidenceIntent)=>sent.push(m)}}]});
 return {sent,store:TestBed.inject(HandoffEvidenceStore)};
}
describe('Exact handoff and evidence presentation',()=>{
 it('renders both participant directions once, exact role/title and no invented completion',()=>{
   const {store}=setup();expect(store.bindSnapshot(page())).toBe(true);expect(pushHistory(store)).toBe(true);
   expect(store.view().rows[0]).toMatchObject({direction:'outgoing',state:'API admitted',source:{name:source.title,navigable:false},target:{name:target.title,navigable:true,icon:'icons/agent-verifier.svg'}});
   expect(pushHistory(store,history({...row,direction:'incoming'},target))).toBe(false);
   const prior=store.view().scope;store.clear();expect(store.bindSnapshot(page(target.id))).toBe(true);
   expect(pushHistory(store,history({...row,direction:'incoming'},target))).toBe(true);
   expect(store.view().rows).toHaveLength(1);expect(store.view().rows[0]).toMatchObject({direction:'incoming',source:{name:source.title,navigable:true},target:{name:target.title,navigable:false}});
   expect(store.navigate(prior,row.eventId)).toBe(false);
 });
 it('loads exact lazy detail, rejects unsafe/foreign receipt, admits only counterpart navigation',()=>{
   const {store,sent}=setup();store.bindSnapshot(page());pushHistory(store);
   const scope=store.view().scope;
   expect(store.toggleHandoff(scope,id(99))).toBe(false);
   expect(store.toggleHandoff(scope,row.eventId)).toBe(true);
   expect(sent[0]).toEqual({version:1,type:'research.handoff-detail.request',requestId:'handoff-1',query:{...base,participant:participant(source),eventId:row.eventId}});
   expect(store.navigate(scope,row.eventId)).toBe(false);
   expect(store.receive({version:1,type:'research.handoff-detail.response',requestId:'handoff-9',detail})).toBe(true);expect(store.view().rows[0]!.detail).toBeUndefined();
   expect(store.receive({version:1,type:'research.handoff-detail.response',requestId:'handoff-1',detail:{...detail,artifacts:['../private']}})).toBe(true);
   expect(store.view().rows[0]!.failed).toBe(true);expect(store.view().rows[0]!.detail).toBeUndefined();
   store.toggleHandoff(scope,row.eventId);expect(store.toggleHandoff(scope,row.eventId)).toBe(true);
   expect(store.receive({version:1,type:'research.handoff-detail.response',requestId:'handoff-2',detail})).toBe(true);
   expect(store.view().rows[0]!.detail).toMatchObject({artifacts:['results/table.csv'],verification:{summary:'Validated report'}});
   expect(store.navigate(scope,row.eventId)).toBe(true);
   expect(sent.at(-1)).toEqual({version:1,type:'research.handoff.navigate',requestId:'handoff-3',query:{...base,participant:participant(source),eventId:row.eventId,target:participant(target)}});
   store.clear();store.bindSnapshot(page());pushHistory(store,history({...row,target:{...target,location:'historical',role:undefined}}));
   expect(store.navigate(store.view().scope,row.eventId)).toBe(false);
   expect(store.toggleHandoff(store.view().scope,row.eventId)).toBe(true);expect(sent.at(-1)?.requestId).toBe('handoff-4');
 });
 it('rejects late old-scope receipts and binds selected real coordinator using independent conversation ID',()=>{
   const {store,sent}=setup();store.bindSnapshot(page());pushHistory(store);store.toggleHandoff(store.view().scope,row.eventId);
   expect(store.bindSnapshot(page(source.id,35))).toBe(true);
   expect(pushHistory(store)).toBe(false);
   expect(store.receive({version:1,type:'research.handoff-detail.response',requestId:'handoff-1',detail})).toBe(true);expect(store.view().rows).toHaveLength(0);
   const coordinator={projectId,generation:'3',viewRevision:35,main:{conversationId:id(7),revision:'3',phase:'active',name:'Coordinator',title:'Main task',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
   expect(store.bindCoordinator(coordinator as Parameters<typeof store.bindCoordinator>[0],'en-US')).toBe(true);
   const m={kind:'coordinator' as const,id:id(7),title:'Main task',role:'coordinator' as const,location:'exact' as const};
   const c={...base,viewRevision:35,participant:participant(m),rows:[{...row,target:m,direction:'incoming'}],hasMore:false};
   expect(pushHistory(store,c as HandoffHistory)).toBe(true);
   expect(store.view().rows[0]).toMatchObject({target:{name:'Main task'},source:{navigable:true}});
   expect(store.navigate(store.view().scope,row.eventId)).toBe(true);expect(sent.at(-1)?.requestId).toBe('handoff-2');
 });
 it('consumes only the requested handoff target coordinator receipt in the exact origin graph and once',()=>{
   const {store,sent}=setup(),main={kind:'coordinator' as const,id:id(7),title:'Main task',role:'coordinator' as const,location:'exact' as const};
   const outgoing=history({...row,target:main});
   const c:CoordinatorSnapshot={projectId,generation:'3',viewRevision:34,main:{conversationId:main.id,revision:'3',phase:'active',name:'Coordinator',title:'Main task',todoCounts:{done:0,total:0},todos:[],delegations:[],hasMoreDelegations:false}};
   store.bindSnapshot(page());pushHistory(store,outgoing);
   expect(store.admitCoordinatorNavigation(c)).toBe(false); // not requested
   expect(store.navigate(store.view().scope,row.eventId)).toBe(true);
   expect(sent.at(-1)).toMatchObject({type:'research.handoff.navigate',query:{target:{kind:'coordinator',id:main.id}}});
   expect(store.admitCoordinatorNavigation({...c,projectId:id(9)})).toBe(false);
   expect(store.admitCoordinatorNavigation({...c,generation:'4'})).toBe(false);
   expect(store.admitCoordinatorNavigation({...c,viewRevision:35})).toBe(false);
   expect(store.admitCoordinatorNavigation({...c,main:{...c.main!,conversationId:id(8)}})).toBe(false);
   expect(store.admitTaskNavigation(page(main.id))).toBe(false);
   expect(store.admitCoordinatorNavigation(c)).toBe(true);
   expect(store.admitCoordinatorNavigation(c)).toBe(false); // consumed
   expect(store.bindCoordinator(c,'en-US')).toBe(true);
 });
 it('requires the current origin epoch for a pending navigation and rejects wrong participant type',()=>{
   const {store}=setup();store.bindSnapshot(page());pushHistory(store);
   expect(store.navigate(store.view().scope,row.eventId)).toBe(true);
   expect(store.admitTaskNavigation(page(source.id))).toBe(false);
   expect(store.admitTaskNavigation(page(target.id,35))).toBe(false);
   const expected=page(target.id);
   expect(store.admitTaskNavigation(expected)).toBe(true);expect(store.admitTaskNavigation(expected)).toBe(false);
   expect(store.navigate(store.view().scope,row.eventId)).toBe(true);
   store.clear();store.bindSnapshot(page());pushHistory(store);
   expect(store.admitTaskNavigation(expected)).toBe(false);
   expect(store.navigate(store.view().scope,row.eventId)).toBe(true);
   store.bindSnapshot(page(source.id,35));
   expect(store.admitTaskNavigation(expected)).toBe(false);
 });
 it('evidence dialog uses explicit project permission, exact typed page+cursor, stale response and denial',()=>{
   const {store,sent}=setup();
   store.bindSnapshot(page());expect(store.openEvidence(store.view().scope)).toBe(false);
   store.clear();store.bindSnapshot(page(projectId));expect(store.openEvidence(store.view().scope)).toBe(false);
   store.clear();store.bindSnapshot(page(projectId,34,true));const scope=store.view().scope;
   expect(store.openEvidence(scope)).toBe(true);expect(sent[0]).toEqual({version:1,type:'research.evidence.request',requestId:'evidence-1',query:evidenceQuery()});
   expect(store.selectEvidence(scope,'claims')).toBe(false);
   const rows=Array.from({length:16},(_,i)=>({...reference,referenceId:id(i+20),title:'Reference '+i}));
   expect(store.receive({version:1,type:'research.evidence.response',requestId:'evidence-1',page:{...evidenceQuery(),total:17,rows,nextOffset:16}})).toBe(true);
   expect(store.view().evidence.records).toHaveLength(16);expect(store.view().evidence.canNext).toBe(true);
   expect(store.pageEvidence(scope,'next')).toBe(true);
   expect(sent[1]).toMatchObject({requestId:'evidence-2',query:evidenceQuery('references',16)});
   expect(store.receive({version:1,type:'research.evidence.response',requestId:'evidence-2',page:{...evidenceQuery('references',16),total:17,rows:[reference]}})).toBe(true);
   expect(store.view().evidence.pageLabel).toBe('17–17 / 17');expect(store.pageEvidence(scope,'next')).toBe(false);
   expect(store.selectEvidence(scope,'claims')).toBe(true);expect(sent[2]).toMatchObject({requestId:'evidence-3',query:evidenceQuery('claims')});
   expect(store.receive({version:1,type:'research.evidence.response',requestId:'evidence-3',page:{...evidenceQuery('claims'),total:1,rows:[{...claim,reasonPreview:'/home/private/file'}]}})).toBe(true);
   expect(store.view().evidence.records).toHaveLength(0);expect(store.view().evidence.error).not.toBe('');
   store.closeEvidence();expect(store.openEvidence(scope)).toBe(true);
   store.bindSnapshot(page(projectId,35,true));expect(store.view().evidence.open).toBe(false);expect(store.openEvidence(scope)).toBe(false);
   expect(store.receive({version:1,type:'research.evidence.response',requestId:'evidence-4',page:{...evidenceQuery(),total:1,rows:[reference]}})).toBe(true);
   expect(store.view().evidence.records).toHaveLength(0);
   expect(store.openEvidence(store.view().scope)).toBe(true);expect(sent.at(-1)).toMatchObject({requestId:'evidence-5',query:{viewRevision:35,offset:0}});
 });
});
@Component({standalone:true,imports:[HandoffCards,ResearchEvidence],template:'<lit-handoff-cards/><lit-research-evidence/>'})
class Canvas{}
describe('Actual Angular handoff and evidence rendered controls',()=>{
 it('displays counterpart role, expandable actual detail, exact native intents, modal evidence and no raw identities',async()=>{
   const sent:HandoffEvidenceIntent[]=[];
   TestBed.configureTestingModule({imports:[Canvas],providers:[HandoffEvidenceStore,{provide:HANDOFF_EVIDENCE_PORT,useValue:{send:(m:HandoffEvidenceIntent)=>sent.push(m)}}]});
   const fixture=TestBed.createComponent(Canvas),store=TestBed.inject(HandoffEvidenceStore),root:HTMLElement=fixture.nativeElement;
   store.bindSnapshot(page());pushHistory(store);fixture.detectChanges();await fixture.whenStable();
   // The jsdom platform lacks native <dialog> methods. Supply only the
   // same platform boundary as the shared modal component's lifecycle tests.
   const dialog=root.querySelector<HTMLDialogElement>('dialog')!;
   if(typeof dialog.showModal!=='function')Object.defineProperty(dialog,'showModal',{configurable:true,value:()=>{dialog.open=true;}});
   if(typeof dialog.close!=='function')Object.defineProperty(dialog,'close',{configurable:true,value:()=>{dialog.open=false;dialog.dispatchEvent(new Event('close'));}});
   expect(root.querySelector('article')?.textContent).toContain('Research evidence');expect(root.querySelector('article')?.textContent).toContain('Verify experiment');
   expect(root.querySelector('img[src="icons/agent-verifier.svg"]')).not.toBeNull();
   expect(root.textContent).not.toContain(source.id);expect(root.textContent).not.toContain(row.eventId);
   root.querySelector<HTMLButtonElement>('.handoff-summary')!.click();fixture.detectChanges();
   expect(sent[0]).toMatchObject({requestId:'handoff-1',query:{eventId:row.eventId}});
   expect(root.querySelector('.handoff-detail')?.textContent).toContain('Loading');
   store.receive({version:1,type:'research.handoff-detail.response',requestId:'handoff-1',detail});fixture.detectChanges();
   expect(root.querySelector('.handoff-detail')?.textContent).toContain('results/table.csv');
   root.querySelector<HTMLButtonElement>('button.handoff-endpoint')!.click();expect(sent[1]).toMatchObject({type:'research.handoff.navigate',query:{target:{id:target.id}}});
   store.clear();store.bindSnapshot(page(projectId,34,true));fixture.detectChanges();
   root.querySelector<HTMLButtonElement>('.evidence-trigger')!.click();fixture.detectChanges();await fixture.whenStable();fixture.detectChanges();
   expect(root.querySelector('dialog')?.open).toBe(true);
   store.receive({version:1,type:'research.evidence.response',requestId:'evidence-1',page:{...evidenceQuery(),total:1,rows:[reference]}});fixture.detectChanges();
   expect(root.querySelector('.evidence-record')?.textContent).toContain('Original Reference');expect(root.textContent).not.toContain(reference.unitId);
   const claimTab=[...root.querySelectorAll<HTMLButtonElement>('button[role="tab"]')].find(b=>b.textContent==='Claims')!;claimTab.click();fixture.detectChanges();
   expect(sent.at(-1)).toMatchObject({requestId:'evidence-2',query:{selection:'claims'}});
   store.receive({version:1,type:'research.evidence.response',requestId:'evidence-2',page:{...evidenceQuery('claims'),total:1,rows:[claim]}});fixture.detectChanges();
   expect(root.querySelector('.evidence-record')?.textContent).toContain('Actual recorded assessment');
   store.bindSnapshot(page(projectId,35,true));fixture.detectChanges();await fixture.whenStable();expect(root.querySelector('dialog')?.open).toBe(false);
 });
});
