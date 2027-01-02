import {computed, inject, Injectable, InjectionToken, signal, type OnDestroy} from '@angular/core';
import {decodeBoardEventBatch,projectBoardEvents,type BoardStreamRecord} from '../../../../../src/board-event-journal.js';
import type {BoardGraphProjection} from '../../../../../src/board-projection.js';
import {boardReservation,ConveyorRoll,prepareAppend,projectConveyor,projectLive,ROW_HEIGHT,RESERVE_MS,type ActualSource,type FrameDriver,type LiveProjection,type ProjectionFrame} from '../../../../../src/two-phase-conveyor.js';
import type {ConveyorMeasurement} from '../../../../../src/two-phase-conveyor.js';
import {slantedScrollbarGeometry,slantedScrollbarFraction,slantedScrollbarOffset,type ScrollRailPoint} from '../../../../../src/scroll-rail-geometry.js';
type Locale='zh-CN'|'en-US';
const zero:ConveyorMeasurement={height:0,plane:{left:0,top:0,width:0,height:0},metrics:{planeWidth:0,planeHeight:0,contentWidth:0,centerOffset:0,topOffset:0}};
const frameDriver:FrameDriver={now:()=>performance.now(),requestFrame:cb=>requestAnimationFrame(cb),cancelFrame:id=>cancelAnimationFrame(id)};
export const EVENT_TRACK_DRIVER=new InjectionToken<FrameDriver>('event track frame driver',{providedIn:'root',factory:()=>frameDriver});
export const EVENT_TRACK_SOURCE=new InjectionToken<(record:BoardStreamRecord)=>ActualSource|undefined>('admitted card source',{providedIn:'root',factory:()=>()=>undefined});
interface Pending{record:BoardStreamRecord;live:boolean}
type VisualFrame=ProjectionFrame&{drop?:LiveProjection['drop'];motion?:LiveProjection['motion']};
const blank:VisualFrame={rows:[],logicalExtent:0,logicalScrollTop:0};
const px=(value:number)=>value+'px';
const near=(a:number,b:number)=>Math.abs(a-b)<=1;
function sameMeasure(a:ConveyorMeasurement,b:ConveyorMeasurement){
 return near(a.height,b.height)&&near(a.plane.left,b.plane.left)&&near(a.plane.top,b.plane.top)&&near(a.plane.width,b.plane.width)&&near(a.plane.height,b.plane.height)&&near(a.metrics.planeWidth,b.metrics.planeWidth)&&near(a.metrics.planeHeight,b.metrics.planeHeight)&&near(a.metrics.contentWidth,b.metrics.contentWidth)&&near(a.metrics.centerOffset,b.metrics.centerOffset)&&near(a.metrics.topOffset,b.metrics.topOffset);
}
let sequence=0;
/** The admitted RPC journal remains the authority. The store accepts only
 * decoded exact-scope batches/cursors. It owns visual chronology, not tasks,
 * event generation, RPC discovery or inferred source cards. */
@Injectable()
export class EventTrackStore implements OnDestroy{
 private readonly driver=inject(EVENT_TRACK_DRIVER);
 private readonly source=inject(EVENT_TRACK_SOURCE);
 private readonly roller=new ConveyorRoll(this.driver);
 private readonly language=signal<Locale>('zh-CN');
 private readonly frame=signal<VisualFrame>(blank);
 private readonly measured=signal<ConveyorMeasurement>(zero);
 private readonly records=signal<ReadonlyMap<string,BoardStreamRecord>>(new Map());
 private readonly reservationState=signal(boardReservation(0,0,0));
 private readonly gap=signal(false);
 private canonical:BoardStreamRecord[]=[];
 private presented:BoardStreamRecord[]=[];
 private queue:Pending[]=[];
 private scope?:{projectId:string;generation:string};
 private cursor='0';
 private generation=0;
 private previousRevision=0;
 private available=0;
 private reduced=false;
 private follow=true;
 private destroyed=false;
 private opened=false;
 private retired=false;
 private ownerUntil=0;
 private wheelFrame?:number;
 private wheelTarget?:number;
 private reserving?:number;
 private running=false;
 private reserveFrame?:number;
 private rollAbort?:AbortController;
 private drag?:{id:number;anchorRatio:number};
 private dragActive=signal(false);
 readonly dragging=this.dragActive.asReadonly();
 readonly reservation=this.reservationState.asReadonly();
 readonly historyGap=this.gap.asReadonly();
 readonly motion=computed(()=>this.frame().motion??null);
 readonly scrollId='litshop-angular-event-track-'+(++sequence);
 readonly scrollLabel=computed(()=>this.language()==='en-US'?'Scroll':'滚动');
 readonly gapLabel=computed(()=>this.language()==='en-US'?'Earlier history is no longer retained':'部分早期记录已不再保留');
 readonly logicalExtent=computed(()=>this.frame().logicalExtent);
 readonly scrollTop=computed(()=>this.frame().logicalScrollTop);
 readonly rail=computed(()=>{const m=this.measured(),f=this.frame();return slantedScrollbarGeometry(m.plane.width,m.plane.height,f.logicalExtent,m.height,f.logicalScrollTop);});
 readonly railViewBox=computed(()=>{const p=this.measured().plane;return `0 0 ${p.width} ${p.height}`;});
 readonly rows=computed(()=>{
  const f=this.frame(),records=this.records(),locale=this.language();
  const record=(key:string)=>{const r=records.get(key);return r&&{id:key,title:r.title??'',text:r.text,dateTime:new Date(r.timeMs).toISOString(),time:new Intl.DateTimeFormat(locale,{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false}).format(r.timeMs)};};
  const rows=f.rows.flatMap(row=>{
   const r=record(row.key);if(!r)return [];
   return [{record:r,drop:false,phase:null as string|null,depth:String(row.depth),front:String(row.front),style:{
    '--stream-row-width':px(row.width),'--stream-row-top':px(f.logicalScrollTop+row.top),'--stream-row-height':px(row.height),
    '--stream-ink-percent':row.inkPercent+'%','--stream-icon-opacity':String(row.iconOpacity),'--stream-font-size':px(row.fontSize),'--stream-icon-size':px(row.iconSize),
    '--stream-strip-percent':row.stripPercent+'%','--stream-row-opacity':String(row.opacity),'--stream-text-opacity':String(row.textOpacity),
   } as Record<string,string>}];
  });
  if(f.drop){const d=f.drop,r=record(d.eventKey);if(r)rows.push({record:r,drop:true,phase:d.phase,depth:'0',front:'true',style:{
   left:px(d.left),top:px(d.top),width:px(d.width),height:px(d.height),opacity:String(d.opacity),'--stream-text-opacity':String(d.textOpacity),'--stream-font-size':px(d.fontSize),
   '--stream-icon-size':px(d.iconSize),'--stream-strip-percent':d.stripPercent+'%','--stream-ink-percent':d.inkPercent+'%','--stream-icon-opacity':String(d.iconOpacity),
   '--stream-drop-radius':px(d.shapeRadius),'--stream-drop-inset':px(d.stripInset),
  }});}
  return rows;
 });
 setViewport(available:number,reduced:boolean,locale:Locale):void{
  this.language.set(locale);
  if(!Number.isFinite(available)||available<0)return;
  const changed=this.available!==available,wasReduced=this.reduced;
  this.available=available;this.reduced=reduced;
  if(changed&&this.opened&&this.reserving===undefined){this.interrupt(this.follow);this.reservationState.set(boardReservation(available,this.canonical.length,RESERVE_MS));}
  if(reduced&&!wasReduced){this.finishReservation();this.interrupt(this.follow);}
 }
 measure(measurement:ConveyorMeasurement):void{
  const prev=this.measured();if(sameMeasure(prev,measurement))return;
  this.measured.set(measurement);
  if(this.running&&!sameMeasure(prev,measurement))this.interrupt(this.follow);
  if(this.reserving===undefined){this.paint(this.follow);this.maybeDrain();}
 }
 apply(raw:unknown,view:BoardGraphProjection,options:{animateEntrance?:boolean}={}):boolean{
  if(this.destroyed||this.retired)return false;
  if(this.scope&&(this.scope.projectId!==view.projectId||this.scope.generation!==view.generation)){
   this.retired=true;this.finishReservation();this.interrupt(false);this.canonical=[];this.presented=[];this.records.set(new Map());this.frame.set(blank);this.reservationState.set(boardReservation(this.available,0,0));return false;
  }
  const batch=decodeBoardEventBatch(raw);
  if(!batch||batch.afterSequence!==this.cursor||view.revision<this.previousRevision||
    this.scope&&(this.scope.projectId!==batch.projectId||this.scope.generation!==batch.generation))return false;
  const records=projectBoardEvents(batch,view,this.language());if(!records)return false;
  const retained=this.records(),incoming=new Set<string>();
  for(const record of records){
   if(incoming.has(record.id)||record.receiptFingerprint.length>16384||retained.has(record.id)&&retained.get(record.id)!.receiptFingerprint!==record.receiptFingerprint)return false;
   incoming.add(record.id);
  }
  const initial=!this.scope,reset=initial||batch.historyGap;
  const fresh=reset?records:records.filter(record=>!retained.has(record.id));
  if((reset?0:this.canonical.length)+fresh.length>8192)return false;
  this.scope={projectId:batch.projectId,generation:batch.generation};this.cursor=batch.highWaterSequence;this.previousRevision=view.revision;
  if(batch.historyGap)this.gap.set(true);
  if(reset){
   this.interrupt(true);this.follow=true;this.canonical=fresh;
   this.records.set(new Map(fresh.map(r=>[r.id,r])));
   if(options.animateEntrance&&!batch.historyGap&&!this.reduced){
    this.presented=[];const slots=boardReservation(this.available,fresh.length,RESERVE_MS).slots;
    this.queue=slots?fresh.slice(-slots).map(record=>({record,live:false})):[];
    if(!slots)this.presented=fresh.slice();
   }else{this.queue=[];this.presented=fresh.slice();}
  }else{
   this.canonical=[...this.canonical,...fresh];this.records.set(new Map(this.canonical.map(r=>[r.id,r])));
   if(!this.follow||this.reduced||this.wheelFrame!==undefined||this.drag)this.interrupt(this.follow&&this.wheelFrame===undefined&&!this.drag);else this.queue.push(...fresh.map(record=>({record,live:true})));
  }
  if(!this.canonical.length){this.finishReservation();this.opened=false;this.reservationState.set(boardReservation(this.available,0,0));this.frame.set(blank);return true;}
  if(!this.opened)this.beginReservation();else if(this.reserving===undefined){if(!this.queue.length)this.paint(this.follow);this.maybeDrain();}
  return true;
 }
 private beginReservation():void{
  this.opened=true;
  if(this.reduced){this.finishReservation();this.paint(this.follow);return;}
  const started=this.driver.now();this.reserving=started;
  const tick=(now:number)=>{
   if(this.destroyed||this.reserving!==started)return;
   const elapsed=now-started,next=boardReservation(this.available,this.canonical.length,elapsed);
   this.reservationState.set(next);
   if(elapsed>=RESERVE_MS){this.reserving=undefined;this.reserveFrame=undefined;this.paint(this.follow);this.maybeDrain();}
   else this.reserveFrame=this.driver.requestFrame(tick);
  };tick(started);
 }
 private finishReservation():void{
  if(this.reserveFrame!==undefined)this.driver.cancelFrame(this.reserveFrame);
  this.reserveFrame=undefined;this.reserving=undefined;
  this.reservationState.set(boardReservation(this.available,this.canonical.length,RESERVE_MS));
 }
 private paint(follow:boolean):void{
  if(this.destroyed)return;
  if(this.reserving!==undefined){this.frame.set(blank);return;}
  const m=this.measured(),keys=this.presented.map(r=>r.id);
  this.frame.set(projectConveyor({records:keys,height:m.height,metrics:m.metrics,logicalScrollTop:follow?Math.max(0,keys.length*ROW_HEIGHT-m.height):this.frame().logicalScrollTop}));
 }
 private interrupt(follow:boolean):void{
  const before=this.frame().logicalScrollTop,index=Math.min(this.presented.length-1,Math.floor(before/ROW_HEIGHT)),anchor=this.presented[index]?.id,offset=before-index*ROW_HEIGHT;
  this.generation++;this.rollAbort?.abort();this.queue=[];this.presented=this.canonical.slice();this.follow=follow;
  if(!follow&&anchor){const index=this.presented.findIndex(r=>r.id===anchor);if(index>=0)this.frame.update(f=>({...f,logicalScrollTop:index*ROW_HEIGHT+offset}));}
  this.paint(follow);
 }
 private maybeDrain():void{
  if(this.destroyed||this.running||!this.queue.length||this.reserving!==undefined||!this.follow||this.reduced)return;
  const m=this.measured(),height=this.reservation().trackHeight;
  if(!height||m.height<=0||!near(m.height,height))return;
  void this.drain();
 }
 private async drain():Promise<void>{
  if(this.running)return;this.running=true;
  const generation=this.generation;let carryIn=false;
  try{
   while(generation===this.generation&&!this.destroyed&&this.queue.length){
    const item=this.queue.shift()!,record=item.record,next=[...this.presented,record],plan=prepareAppend(this.presented.map(r=>r.id),next.map(r=>r.id),record.id);
    if(!plan){this.interrupt(this.follow);break;}
    this.presented=next;
    const controller=new AbortController(),m=this.measured();this.rollAbort=controller;
    // Only verified affected-task or coordinator identities are eligible.
    // The owner must resolve an actual visible card for that exact record.
    const task=!!record.sourceTaskId&&record.sourceTaskId===record.taskId&&!record.coordinatorConversationId;
    const main=!!record.sourceCoordinatorId&&record.sourceCoordinatorId===record.coordinatorConversationId&&record.taskId==='';
    let source:ActualSource|undefined;try{if(item.live&&task!==main)source=this.source(record);}catch{/* Missing visual origin is not a failed record. */}
    let carryOut=false;
    const completed=await this.roller.run(plan,controller.signal,(stage,_plan,elapsed)=>{
     if(generation!==this.generation||!sameMeasure(m,this.measured())){controller.abort();return;}
     this.frame.set(projectLive({records:plan.records,append:plan,height:m.height,metrics:m.metrics,logicalScrollTop:this.frame().logicalScrollTop},elapsed,m.plane,source,stage));carryOut=stage.carryOut===true;
    },this.reduced,{carryIn,hasNext:()=>this.queue.length>0});
    if(generation!==this.generation||this.destroyed)break;
    if(!completed){this.interrupt(this.follow);break;}
    carryIn=carryOut;
   }
   if(generation===this.generation&&!this.destroyed){this.presented=this.canonical.slice();this.paint(true);}
  }finally{this.running=false;this.rollAbort=undefined;this.maybeDrain();}
 }
 ownerScroll(top:number):void{
  if(this.destroyed||!Number.isFinite(top))return;
  if(this.running||this.queue.length)this.interrupt(false);
  const frame=this.frame(),m=this.measured(),value=Math.max(0,Math.min(frame.logicalExtent-m.height,top));
  this.frame.update(f=>({...f,logicalScrollTop:value}));this.follow=frame.logicalExtent-m.height-value<=2;this.paint(this.follow);
 }
 interruptOwner():void{this.ownerUntil=this.driver.now()+2000;this.cancelWheel();if(this.running||this.queue.length)this.interrupt(false);}
 private cancelWheel():void{if(this.wheelFrame!==undefined)this.driver.cancelFrame(this.wheelFrame);this.wheelFrame=undefined;this.wheelTarget=undefined;}
 nativeScroll(top:number):void{if(this.driver.now()<=this.ownerUntil&&Math.abs(top-this.scrollTop())>.5)this.ownerScroll(top);}
 visibilityHidden():void{this.cancelWheel();this.finishReservation();this.interrupt(this.follow);}
 wheel(delta:number,mode:number):boolean{
  if(!delta||this.logicalExtent()<=this.measured().height)return false;
  const m=this.measured(),unit=mode===1?ROW_HEIGHT:mode===2?m.height:1;
  this.ownerUntil=this.driver.now()+2000;if(this.running||this.queue.length)this.interrupt(false);
  const start=this.scrollTop(),step=Math.max(-3*m.height,Math.min(3*m.height,delta*unit)),pending=this.wheelTarget??start;
  const target=Math.max(0,Math.min(this.logicalExtent()-m.height,((pending-start)*step<0?start:pending)+step));
  if(Math.abs(target-start)<.01)return false;
  this.cancelWheel();if(this.reduced){this.ownerScroll(target);return true;}
  this.wheelTarget=target;this.follow=false;const began=this.driver.now();
  const tick=(now:number)=>{const t=Math.max(0,Math.min(1,(now-began)/260)),p=t*t*(3-2*t);this.ownerScroll(start+(target-start)*p);
   if(t<1)this.wheelFrame=this.driver.requestFrame(tick);else this.cancelWheel();};
  this.wheelFrame=this.driver.requestFrame(tick);return true;
 }
 startRail(id:number,p:ScrollRailPoint,onThumb:boolean):boolean{
  this.interruptOwner();const g=this.rail();if(!g||this.drag)return false;
  const anchor=onThumb?Math.max(0,Math.min(g.thumbFraction,slantedScrollbarFraction(g,p)-g.startFraction)):g.thumbFraction/2;
  this.drag={id,anchorRatio:anchor/g.thumbFraction};this.dragActive.set(true);
  if(!onThumb)this.ownerScroll(slantedScrollbarOffset(g,p,anchor));return true;
 }
 moveRail(id:number,p:ScrollRailPoint):boolean{
  const g=this.rail(),d=this.drag;if(!g||d?.id!==id)return false;
  this.ownerScroll(slantedScrollbarOffset(g,p,d.anchorRatio*g.thumbFraction));return true;
 }
 releaseRail(id:number):boolean{if(this.drag?.id!==id)return false;this.drag=undefined;this.dragActive.set(false);return true;}
 key(key:string,shift:boolean):boolean{
  if(!['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','PageUp','PageDown','Home','End',' '].includes(key))return false;
  this.interruptOwner();
  const height=this.measured().height,top=this.scrollTop();
  const delta=['ArrowDown','ArrowRight'].includes(key)?ROW_HEIGHT:['ArrowUp','ArrowLeft'].includes(key)?-ROW_HEIGHT:key==='PageDown'||key===' '&&!shift?height:-height;
  this.ownerScroll(key==='Home'?0:key==='End'?this.logicalExtent():top+delta);return true;
 }
 ngOnDestroy():void{this.destroyed=true;this.cancelWheel();if(this.reserveFrame!==undefined)this.driver.cancelFrame(this.reserveFrame);this.rollAbort?.abort();this.queue=[];}
}
