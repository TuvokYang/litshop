/** Read-only research board host for the recovered dev branch. Only actual,
 * host-decoded project progress enters the graph; no main agent or activity is
 * inferred from a task title, dependency or a mutable checklist snapshot. */
import {taskDisplayTitle,type ProgressTaskRow,type ResearchSnapshot,type GraphControlSummary} from './contracts.js';
import type {CoordinatorMain,CoordinatorSnapshot} from './coordinator-presentation.js';
import type {ResearchProject} from './browser-host.js';
import {boardReservation,RESERVE_MS} from './two-phase-conveyor.js';
import type {BoardSignalVisual} from './research-board-events.js';
import {ResearchTaskHistory} from './research-task-history.js';
import {createEvidenceDialog,type EvidenceLoader} from './research-evidence-dialog.js';
import {createGraphRecordsDialog} from './research-graph-records.js';
export type BoardNodeInput={id:string;title:string;task:ProgressTaskRow;coordinator?:never}|{id:string;title:string;coordinator:CoordinatorMain;task?:never};
export interface BoardEdgeInput {id:string;from:string;to:string;kind:'dependency'|'delegation'}
export interface BoardGraphProjection {projectId:string;generation:string;revision:number;title:string;nodes:BoardNodeInput[];edges:BoardEdgeInput[];partial:boolean;canSelectTask:boolean;coordinatorId?:string;graphControl?:GraphControlSummary}
const nodeKey=(id:string)=>'task:'+id;
export function projectBoardProjection(project:ResearchProject,snapshot:ResearchSnapshot,coordinator?:CoordinatorSnapshot):BoardGraphProjection|undefined{
 const progress=snapshot.progress;
 if(snapshot.projectId!==project.id||snapshot.taskId!==project.id||progress?.selection!=='project'||!Number.isSafeInteger(snapshot.revision)||snapshot.revision<=0||!progress.tasks)return;
 const rows=progress.tasks;if(rows.length>256||new Set(rows.map(row=>row.id)).size!==rows.length)return;
 const ids=new Set(rows.map(row=>row.id));const nodes:BoardNodeInput[]=rows.map(task=>({id:nodeKey(task.id),title:taskDisplayTitle(task.title,task.permanentTitle),task}));
 const edges:BoardEdgeInput[]=[],seen=new Set<string>();let partial=progress.hasMoreTasks===true;
 for(const task of rows)for(const from of task.dependencies??[]){if(from===task.id||!ids.has(from)){partial=true;continue}const edgeId='dep:'+from+':'+task.id;if(seen.has(edgeId))continue;seen.add(edgeId);edges.push({id:edgeId,from:nodeKey(from),to:nodeKey(task.id),kind:'dependency'});}
 const main=coordinator?.projectId===project.id&&coordinator.generation===project.generation&&coordinator.viewRevision===snapshot.revision?coordinator.main:undefined;
 let coordinatorId:string|undefined;
 if(main&&!ids.has(main.conversationId)){
   coordinatorId='coordinator:'+main.conversationId;nodes.unshift({id:coordinatorId,title:main.title??main.name,coordinator:main});partial||=main.hasMoreDelegations;
   for(const d of main.delegations){if(d.sourceConversationId!==main.conversationId||!ids.has(d.childTaskId)){partial=true;continue}const id='delegate:'+d.sequence+':'+d.childTaskId;if(seen.has(id))continue;seen.add(id);edges.push({id,from:coordinatorId,to:nodeKey(d.childTaskId),kind:'delegation'})}
 }
 return {projectId:project.id,generation:project.generation,revision:snapshot.revision,title:project.name,nodes,edges,partial,canSelectTask:progress.canSelectTask===true,graphControl:progress.graphControl,...(coordinatorId?{coordinatorId}:{})};
}
/** Bound the track to 20% of actual main content after its header. No row is
 * invented when the source is absent or the viewport cannot fit one safely. */
export interface BoardReservation {available:number;graphHeight:number;trackHeight:number;bottomGap:number}
export function researchBoardReservation(totalHeight:number,headerHeight:number,hasActualRecords:boolean):BoardReservation{
 const finite=(n:number)=>Number.isFinite(n)?Math.max(0,n):0,available=Math.max(0,finite(totalHeight)-finite(headerHeight));
 const actual=boardReservation(available,hasActualRecords?1:0,RESERVE_MS);
 return {available,graphHeight:actual.graphHeight,trackHeight:actual.planeHeight,bottomGap:actual.bottomGap};
}
export function researchBoardReservationFrame(from:number,to:number,progress:number):number{
 const p=Number.isFinite(progress)?Math.max(0,Math.min(1,progress)):0,eased=p*p*(3-2*p);return from+(to-from)*eased;
}
export interface BoardGraphHost {update(view:BoardGraphProjection):void;animateSignal?(signal:BoardSignalVisual,abort:AbortSignal):Promise<void>;dispose():void}
export interface BoardTrackHost<Row extends {id:string}> {setBaseline(records:readonly Row[],options?:{animateEntrance?:boolean}):boolean|Promise<boolean>;append(record:Row,admittedEventKey:string):boolean|Promise<boolean>;dispose():void}
export type BoardMountGraph=(root:HTMLElement,view:BoardGraphProjection,selectTask:(actualTaskId:string,kind?:'task'|'coordinator')=>void)=>BoardGraphHost;
export type BoardMountTrack<Row extends {id:string}>=(root:HTMLElement)=>BoardTrackHost<Row>;
const node=<K extends keyof HTMLElementTagNameMap>(doc:Document,tag:K,className:string)=>{const result=doc.createElement(tag);result.className=className;return result};
/** A browser-only lifecycle host. The graph renderer and event conveyor stay
 * separate; actual projection/receipt authorities belong to the RPC adapter.
 * Only callers with an already validated journal may call baseline/append.
 * Existing recovered dev has no such journal endpoint and must leave the track
 * hidden, not fabricate events from its current-state progress snapshot. */
export class ResearchBoardShell<Row extends {id:string;signal?:BoardSignalVisual}> {
 readonly root:HTMLElement;readonly header:HTMLElement;readonly graph:HTMLElement;readonly track:HTMLElement;readonly trackContent:HTMLElement;
 private evidenceDialog?:ReturnType<typeof createEvidenceDialog>;private recordsDialog?:HTMLDialogElement;private projection:BoardGraphProjection;private graphHost:BoardGraphHost;private history:ResearchTaskHistory;private trackHost?:BoardTrackHost<Row>;private closed=false;private sourceSeen=new Map<string,string>();private reserved=false;private hasRecords=false;private pending?:AbortController;private resize?:ResizeObserver;private chain:Promise<unknown>=Promise.resolve();
 constructor(parent:HTMLElement,projection:BoardGraphProjection,graphMount:BoardMountGraph,trackMount:BoardMountTrack<Row>|undefined,selectTask:(taskId:string,kind?:'task'|'coordinator')=>void,private readonly evidenceLoader?:EvidenceLoader){
  const doc=parent.ownerDocument;this.projection=projection;this.root=node(doc,'section','browser-research-board');this.header=node(doc,'header','research-board-header');this.renderHeader();
  this.graph=node(doc,'div','research-board-scroll');this.track=node(doc,'section','research-board-log');this.trackContent=node(doc,'div','research-board-log-lines');this.track.hidden=true;this.track.append(this.trackContent);
  const navigate=(id:string,kind:'task'|'coordinator'='task')=>{if(this.closed)return;if(kind==='coordinator'&&this.projection.nodes.some(n=>n.coordinator?.conversationId===id))selectTask(id,'coordinator');else if(kind==='task'&&this.projection.canSelectTask&&this.projection.nodes.some(n=>n.task?.id===id))selectTask(id,'task')};
  this.history=new ResearchTaskHistory(doc,()=>doc.documentElement?.lang??'zh-CN',navigate);this.history.update(projection);
  const body=node(doc,'div','research-board-body'),canvas=node(doc,'div','research-board-canvas-area');canvas.append(this.graph,this.track);body.append(this.history.root,canvas);this.root.append(this.header,body);parent.append(this.root);
  this.graphHost=graphMount(this.graph,projection,navigate);
  if(trackMount){this.trackHost=trackMount(this.trackContent);this.resize=new ResizeObserver(()=>{if(this.closed||!this.hasRecords||this.root.hasAttribute('data-board-reservation'))return;const stable=this.measure(true);this.writeHeight(stable.trackHeight,stable.bottomGap);this.reserved=stable.trackHeight>0});this.resize.observe(this.root);this.resize.observe(this.header)}
 }
 update(projection:BoardGraphProjection){if(this.closed||projection.projectId!==this.projection.projectId||projection.generation!==this.projection.generation||projection.revision<this.projection.revision)return false;const key=(p:BoardGraphProjection)=>JSON.stringify([p.title,p.graphControl,p.nodes.flatMap(n=>n.task?[n.task.title,n.task.permanentTitle,n.task.graphPin,n.task.actualAgent?.graphRevision]:[])]);const changed=key(projection)!==key(this.projection);if(projection.revision!==this.projection.revision)this.evidenceDialog?.invalidate();this.projection=projection;if(changed)this.renderHeader();this.history.update(projection);this.graphHost.update(projection);return true}
 private renderHeader(){
  const doc=this.root.ownerDocument;this.recordsDialog?.close();this.recordsDialog?.remove();this.recordsDialog=undefined;
  const label=node(doc,'span','research-board-title');label.textContent=this.projection.title;this.header.replaceChildren(label);
  if(this.evidenceLoader){const button=node(doc,'button','research-board-graph-records');button.type='button';button.title=doc.documentElement.lang==='en-US'?'Related evidence':'关联文献';button.setAttribute('aria-label',button.title);const icon=node(doc,'img','research-evidence-icon');icon.src=new URL('icons/lit-unit.svg',import.meta.url).href;icon.alt='';button.append(icon);
   button.onclick=()=>{if(this.closed||!this.evidenceLoader)return;this.evidenceDialog?.dispose();const p=this.projection,view=createEvidenceDialog(doc,{projectId:p.projectId,generation:p.generation,viewRevision:p.revision},this.evidenceLoader,doc.documentElement.lang==='en-US'?'en-US':'zh-CN');this.evidenceDialog=view;this.root.append(view.dialog);view.dialog.showModal();view.start();};this.header.append(button);}
  if(!this.projection.graphControl)return;const open=node(doc,'button','research-board-graph-records');open.type='button';open.title='研究图记录';open.setAttribute('aria-label','研究图记录');
  const svg=doc.createElementNS('http://www.w3.org/2000/svg','svg');svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('aria-hidden','true');const path=doc.createElementNS(svg.namespaceURI,'path');path.setAttribute('d','M10 13.5l4-3m-6 6l-1 1a4 4 0 0 1-5.7-5.7l4-4a4 4 0 0 1 5.7 0m2 0 1-1a4 4 0 0 1 5.7 5.7l-4 4a4 4 0 0 1-5.7 0');path.setAttribute('fill','none');path.setAttribute('stroke','currentColor');path.setAttribute('stroke-width','1.6');path.setAttribute('stroke-linecap','round');svg.append(path);open.append(svg);
  open.addEventListener('click',()=>{if(this.closed||!this.projection.graphControl)return;this.recordsDialog?.remove();const dialog=createGraphRecordsDialog(doc,this.projection.graphControl,this.projection.nodes.flatMap(n=>n.task?[n.task]:[]),this.projection.generation,this.projection.partial);this.recordsDialog=dialog;this.root.append(dialog);dialog.addEventListener('close',()=>{dialog.remove();if(this.recordsDialog===dialog)this.recordsDialog=undefined},{once:true});dialog.showModal();});this.header.append(open);
 }
 private measure(hasRecords:boolean){return researchBoardReservation(this.root.clientHeight,this.header.getBoundingClientRect().height,hasRecords)}
 private writeHeight(height:number,gap:number){const safe=this.measure(true),h=Math.max(0,Math.min(safe.trackHeight,height));this.track.style.setProperty('--board-log-height',h+'px');this.track.style.setProperty('--board-log-gap',Math.min(h,gap)+'px');this.track.hidden=h===0;}
 /** This is the sole board compression phase. It animates actual available
  * pane height, not graph topology or card coordinates. The event conveyor
  * receives no records until this empty bounded track has settled. */
 private async reserve(signal:AbortSignal){
  if(this.closed||signal.aborted||!this.trackHost)return false;const target=this.measure(true);if(target.trackHeight<=0)return false;
  const view=this.root.ownerDocument.defaultView;if(!view)return false;
  if(this.reserved)return !signal.aborted&&!this.track.hidden;
  const from=this.track.hidden?0:this.track.getBoundingClientRect().height,started=view.performance.now(),reduced=view.matchMedia('(prefers-reduced-motion: reduce)').matches,duration=reduced?0:RESERVE_MS;
  this.root.setAttribute('data-board-reservation','compress');
  await new Promise<void>(resolve=>{let frame=0,finished=false;const done=()=>{if(finished)return;finished=true;view.cancelAnimationFrame(frame);signal.removeEventListener('abort',done);resolve()};const step=(now:number)=>{if(this.closed||signal.aborted){done();return}const next=this.measure(true);const elapsed=duration?Math.max(0,now-started):RESERVE_MS,t=Math.min(1,elapsed/RESERVE_MS),frameState=boardReservation(next.available,1,elapsed);this.writeHeight(from?researchBoardReservationFrame(from,next.trackHeight,t):frameState.planeHeight,frameState.bottomGap);if(t<1)frame=view.requestAnimationFrame(step);else done()};signal.addEventListener('abort',done,{once:true});if(signal.aborted)done();else frame=view.requestAnimationFrame(step)});
  if(this.closed||signal.aborted){this.root.removeAttribute('data-board-reservation');return false}
  const final=this.measure(true);this.writeHeight(final.trackHeight,final.bottomGap);this.root.removeAttribute('data-board-reservation');this.reserved=final.trackHeight>0;
  // Wait one real paint boundary before handing any actual record to track.
  await new Promise<void>(resolve=>{const id=view.requestAnimationFrame(()=>{signal.removeEventListener('abort',cancel);resolve()});const cancel=()=>{view.cancelAnimationFrame(id);resolve()};signal.addEventListener('abort',cancel,{once:true});if(signal.aborted)cancel()});
  return this.reserved&&!this.closed&&!signal.aborted;
 }
 private fingerprint(record:Row):string|undefined{
  const typed=record as Row&{receiptFingerprint?:string};
  const value=typed.receiptFingerprint??JSON.stringify(record);return typeof value==='string'&&value.length>0&&value.length<=16384?value:undefined;
 }
 private enqueue(work:(signal:AbortSignal)=>Promise<boolean>):Promise<boolean>{
  const previous=this.chain,controller=new AbortController();const result=previous.catch(()=>undefined).then(async()=>{if(this.closed)return false;this.pending=controller;try{return await work(controller.signal)}finally{if(this.pending===controller)this.pending=undefined}});this.chain=result;return result;
 }
 baseline(records:readonly Row[],animateEntrance=false):Promise<boolean>{
  if(this.closed||!this.trackHost||records.length>4096||records.some(r=>typeof r.id!=='string'||!r.id||r.id.length>256)||new Set(records.map(r=>r.id)).size!==records.length)return Promise.resolve(false);
  const actual=records.slice(),fingerprints=new Map<string,string>();for(const r of actual){const f=this.fingerprint(r);if(!f)return Promise.resolve(false);fingerprints.set(r.id,f)}
  return this.enqueue(async signal=>{
    for(const [id,f] of fingerprints)if(this.sourceSeen.has(id)&&this.sourceSeen.get(id)!==f)return false;
    if(!actual.length){const accepted=await this.trackHost!.setBaseline([]);if(accepted!==true||signal.aborted)return false;this.sourceSeen.clear();this.hasRecords=false;this.reserved=false;this.writeHeight(0,0);return true}
    const prior=this.hasRecords;this.hasRecords=true;const visible=await this.reserve(signal);if(signal.aborted){this.hasRecords=prior;if(!prior){this.reserved=false;this.writeHeight(0,0)}return false}
    const accepted=await this.trackHost!.setBaseline(actual,{animateEntrance:visible&&animateEntrance});if(accepted!==true||signal.aborted){this.hasRecords=prior;if(!prior){this.reserved=false;this.writeHeight(0,0)}return false}
    this.sourceSeen=fingerprints;return true;
  });
 }
 /** The exact immutable source receipt, not a timer/current card title,
  * controls admission. A failed track never poisons retry or advances cursor. */
 append(record:Row,admittedEventKey:string):Promise<boolean>{
  if(this.closed||!this.trackHost||record.id!==admittedEventKey||!record.id||record.id.length>256)return Promise.resolve(false);
  const fingerprint=this.fingerprint(record);if(!fingerprint)return Promise.resolve(false);
  return this.enqueue(async signal=>{
    const seen=this.sourceSeen.get(admittedEventKey);if(seen!==undefined)return seen===fingerprint;
    if(this.sourceSeen.size>=8192)return false;
    const prior=this.hasRecords;this.hasRecords=true;await this.reserve(signal);if(signal.aborted){this.hasRecords=prior;if(!prior){this.reserved=false;this.writeHeight(0,0)}return false}
    if(record.signal&&this.graphHost.animateSignal)try{await this.graphHost.animateSignal(record.signal,signal)}catch{/* Unrouted or hidden signal still has its actual journal row. */}
    if(signal.aborted)return false;
    const accepted=await this.trackHost!.append(record,admittedEventKey);if(accepted!==true||signal.aborted){this.hasRecords=prior;if(!prior){this.reserved=false;this.writeHeight(0,0)}return false;}
    this.sourceSeen.set(admittedEventKey,fingerprint);return true;
  })
 }
 dispose(){if(this.closed)return;this.closed=true;this.evidenceDialog?.dispose();this.pending?.abort();this.resize?.disconnect();this.graphHost.dispose();this.trackHost?.dispose();this.sourceSeen.clear();this.root.remove()}
}
