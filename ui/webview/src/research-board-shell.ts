/** Read-only research board host for the recovered dev branch. Only actual,
 * host-decoded project progress enters the graph; no main agent or activity is
 * inferred from a task title, dependency or a mutable checklist snapshot. */
import type {ProgressTaskRow,ResearchSnapshot} from './contracts.js';
import type {ResearchProject} from './browser-host.js';
import {boardReservation,RESERVE_MS} from './two-phase-conveyor.js';
export interface BoardNodeInput {id:string;title:string;task:ProgressTaskRow}
export interface BoardEdgeInput {id:string;from:string;to:string;kind:'dependency'}
export interface BoardGraphProjection {projectId:string;generation:string;revision:number;title:string;nodes:BoardNodeInput[];edges:BoardEdgeInput[];partial:boolean;canSelectTask:boolean}
const nodeKey=(id:string)=>'task:'+id;
export function projectBoardProjection(project:ResearchProject,snapshot:ResearchSnapshot):BoardGraphProjection|undefined{
 const progress=snapshot.progress;
 if(snapshot.projectId!==project.id||snapshot.taskId!==project.id||progress?.selection!=='project'||!Number.isSafeInteger(snapshot.revision)||snapshot.revision<=0||!progress.tasks)return;
 const rows=progress.tasks;if(rows.length>256||new Set(rows.map(row=>row.id)).size!==rows.length)return;
 const ids=new Set(rows.map(row=>row.id));const nodes=rows.map(task=>({id:nodeKey(task.id),title:task.title,task}));
 const edges:BoardEdgeInput[]=[],seen=new Set<string>();let partial=progress.hasMoreTasks===true;
 for(const task of rows)for(const from of task.dependencies??[]){if(from===task.id||!ids.has(from)){partial=true;continue}const edgeId='dep:'+from+':'+task.id;if(seen.has(edgeId))continue;seen.add(edgeId);edges.push({id:edgeId,from:nodeKey(from),to:nodeKey(task.id),kind:'dependency'});}
 return {projectId:project.id,generation:project.generation,revision:snapshot.revision,title:project.name,nodes,edges,partial,canSelectTask:progress.canSelectTask===true};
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
export interface BoardGraphHost {update(view:BoardGraphProjection):void;dispose():void}
export interface BoardTrackHost<Row extends {id:string}> {setBaseline(records:readonly Row[],options?:{animateEntrance?:boolean}):boolean|void|Promise<boolean|void>;append(record:Row,admittedEventKey:string):boolean|void|Promise<boolean|void>;dispose():void}
export type BoardMountGraph=(root:HTMLElement,view:BoardGraphProjection,selectTask:(actualTaskId:string)=>void)=>BoardGraphHost;
export type BoardMountTrack<Row extends {id:string}>=(root:HTMLElement)=>BoardTrackHost<Row>;
const node=<K extends keyof HTMLElementTagNameMap>(doc:Document,tag:K,className:string)=>{const result=doc.createElement(tag);result.className=className;return result};
/** A browser-only lifecycle host. The graph renderer and event conveyor stay
 * separate; actual projection/receipt authorities belong to the RPC adapter.
 * Only callers with an already validated journal may call baseline/append.
 * Existing recovered dev has no such journal endpoint and must leave the track
 * hidden, not fabricate events from its current-state progress snapshot. */
export class ResearchBoardShell<Row extends {id:string}> {
 readonly root:HTMLElement;readonly header:HTMLElement;readonly graph:HTMLElement;readonly track:HTMLElement;readonly trackContent:HTMLElement;
 private projection:BoardGraphProjection;private graphHost:BoardGraphHost;private trackHost?:BoardTrackHost<Row>;private closed=false;private sourceSeen=new Set<string>();private reserved=false;private hasRecords=false;private pending?:AbortController;private resize?:ResizeObserver;private chain:Promise<unknown>=Promise.resolve();
 constructor(parent:HTMLElement,projection:BoardGraphProjection,graphMount:BoardMountGraph,trackMount:BoardMountTrack<Row>|undefined,selectTask:(taskId:string)=>void){
  const doc=parent.ownerDocument;this.projection=projection;this.root=node(doc,'section','browser-research-board');this.header=node(doc,'header','research-board-header');this.header.textContent=projection.title;
  this.graph=node(doc,'div','research-board-scroll');this.track=node(doc,'section','research-board-log');this.trackContent=node(doc,'div','research-board-log-lines');this.track.hidden=true;this.track.append(this.trackContent);this.root.append(this.header,this.graph,this.track);parent.append(this.root);
  this.graphHost=graphMount(this.graph,projection,id=>{if(!this.closed&&this.projection.canSelectTask&&this.projection.nodes.some(n=>n.task.id===id))selectTask(id)});
  if(trackMount){this.trackHost=trackMount(this.trackContent);this.resize=new ResizeObserver(()=>{if(this.closed||!this.hasRecords||this.root.hasAttribute('data-board-reservation'))return;const stable=this.measure(true);this.writeHeight(stable.trackHeight,stable.bottomGap);this.reserved=stable.trackHeight>0});this.resize.observe(this.root);this.resize.observe(this.header)}
 }
 update(projection:BoardGraphProjection){if(this.closed||projection.projectId!==this.projection.projectId||projection.generation!==this.projection.generation||projection.revision<this.projection.revision)return false;this.projection=projection;this.header.textContent=projection.title;this.graphHost.update(projection);return true}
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
 private enqueue(work:(signal:AbortSignal)=>Promise<void>){const previous=this.chain;const controller=new AbortController();this.chain=previous.catch(()=>undefined).then(async()=>{if(this.closed)return;this.pending=controller;try{await work(controller.signal)}finally{if(this.pending===controller)this.pending=undefined}});return this.chain}
 baseline(records:readonly Row[],animateEntrance=false){
  if(this.closed||!this.trackHost||records.length>4096||records.some(r=>typeof r.id!=='string'||!r.id||r.id.length>256)||new Set(records.map(r=>r.id)).size!==records.length)return Promise.resolve(false);
  const actual=records.slice();return this.enqueue(async signal=>{if(!actual.length){this.sourceSeen.clear();this.hasRecords=false;this.reserved=false;this.writeHeight(0,0);await this.trackHost!.setBaseline([]);return}this.hasRecords=true;const visible=await this.reserve(signal);if(signal.aborted)return;this.sourceSeen=new Set(actual.map(r=>r.id));await this.trackHost!.setBaseline(actual,{animateEntrance:visible&&animateEntrance})});
 }
 /** admission is the exact real validated event key, never a timer or a
  * caller-generated display ID. Dedup scope is this actual board instance. */
 append(record:Row,admittedEventKey:string){if(this.closed||!this.trackHost||record.id!==admittedEventKey||!record.id||record.id.length>256)return Promise.resolve(false);return this.enqueue(async signal=>{if(this.sourceSeen.has(admittedEventKey)||this.sourceSeen.size>=8192)return;this.hasRecords=true;await this.reserve(signal);if(signal.aborted)return;this.sourceSeen.add(admittedEventKey);await this.trackHost!.append(record,admittedEventKey)})}
 dispose(){if(this.closed)return;this.closed=true;this.pending?.abort();this.resize?.disconnect();this.graphHost.dispose();this.trackHost?.dispose();this.sourceSeen.clear();this.root.remove()}
}
