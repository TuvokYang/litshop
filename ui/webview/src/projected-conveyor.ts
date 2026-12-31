import {SlantedScrollbar} from './projected-scrollbar.js';
import {applyVisibleProjection,boardReservation,ConveyorRoll,prepareAppend,projectConveyor,projectLive,ROW_HEIGHT,ROLL_MS,type ActualSource,type LiveProjection,type PlaneMetrics,type ProjectionFrame,type StreamRect} from './two-phase-conveyor.js';
export interface ActualRecord {id:string}
/** plane = OUTER trapezoid viewport rect (excluding safety gap), metric
 * offsets locate actual scrolling content relative to that outer rect. */
export interface ConveyorMeasurement {height:number;metrics:PlaneMetrics;plane:StreamRect}
const sameRect=(a:StreamRect,b:StreamRect)=>Math.abs(a.left-b.left)<=1&&Math.abs(a.top-b.top)<=1&&Math.abs(a.width-b.width)<=1&&Math.abs(a.height-b.height)<=1;
export interface ConveyorOptions<T extends ActualRecord> {
 renderRow(record:T):HTMLElement;
 measure():ConveyorMeasurement;
 /** Must resolve only an actual, reviewed, current source card. No inferred
  * source from a model/role name or synthetic event. */
 source?(record:T):ActualSource|undefined;
 reduceMotion?():boolean;
}
/** UI adapter for real committed events. The existing host/RPC supplies the
 * authorized data and admission fence, this component owns presentation only.
 * The caller reserves the empty upper/lower layout using boardReservation.
 * Historical baseline is not a new receipt; it may visually load actual
 * recent rows with no drop, or render immediately. */
export class ProjectedConveyor<T extends ActualRecord>{
 private readonly track:HTMLElement;private readonly options:ConveyorOptions<T>;private readonly extent:HTMLElement;private readonly roller:ConveyorRoll;private readonly view:Window;private readonly nodes=new Map<string,HTMLElement>();private visible=new Set<string>();private real:T[]=[];private presented:T[]=[];private queue:{record:T;allowDrop:boolean}[]=[];private running=false;private closed=false;private controller?:AbortController;private moving?:HTMLElement;private observer?:ResizeObserver;private generation=0;private programmatic=false;private wheelFrame?:number;private wheelTarget?:number;private lastSize?:string;private following=true;private ownerUntil=0;private scrollbar?:SlantedScrollbar;
 constructor(track:HTMLElement,options:ConveyorOptions<T>){
  this.track=track;this.options=options;const view=track.ownerDocument.defaultView;if(!view)throw Error('Conveyor needs an attached document');this.view=view;this.roller=new ConveyorRoll({now:()=>view.performance.now(),requestFrame:cb=>view.requestAnimationFrame(cb),cancelFrame:id=>view.cancelAnimationFrame(id)});
  this.extent=track.ownerDocument.createElement('div');this.extent.className='projected-conveyor-extent';this.extent.setAttribute('aria-hidden','true');track.classList.add('projected-conveyor');track.tabIndex=0;track.setAttribute('role','log');track.setAttribute('aria-live','off');track.append(this.extent);
  if(track.parentElement?.classList.contains('research-board-log')&&typeof track.ownerDocument.createElementNS==='function')this.scrollbar=new SlantedScrollbar(track,track.parentElement,{metrics:()=>{const m=this.options.measure();return {width:m.plane.width,height:m.plane.height,contentHeight:track.scrollHeight,viewportHeight:track.clientHeight,scrollTop:track.scrollTop}},begin:event=>{this.owner(event);this.following=false},setOffset:offset=>{this.ownerUntil=this.view.performance.now()+2000;track.scrollTop=offset;this.paint(false);this.following=this.nearBottom()},wheel:event=>this.wheel(event)});
  track.addEventListener('scroll',this.scroll,{passive:true});track.addEventListener('wheel',this.wheel,{passive:false});track.addEventListener('pointerdown',this.owner,{passive:true});track.addEventListener('keydown',this.key);view.document.addEventListener('visibilitychange',this.visibility);
  const Resize=view.ResizeObserver;this.lastSize=track.clientWidth+':'+track.clientHeight;if(Resize){this.observer=new Resize(()=>{const size=track.clientWidth+':'+track.clientHeight;if(size===this.lastSize)return;this.lastSize=size;if(this.running)this.interrupt(this.following);else this.paint(this.following)});this.observer.observe(track)}
 }
 private reduced(){return this.options.reduceMotion?.()===true||this.view.matchMedia('(prefers-reduced-motion: reduce)').matches}
 private node(record:T){let row=this.nodes.get(record.id);if(row)return row;row=this.options.renderRow(record);row.classList.add('projected-conveyor-row');row.dataset.eventKey=record.id;this.nodes.set(record.id,row);this.track.append(row);return row}
 private returnMoving(){const row=this.moving;if(!row)return;this.moving=undefined;row.classList.remove('projected-conveyor-drop');row.removeAttribute('data-stream-phase');for(const k of ['left','top','width','height','opacity','--stream-drop-radius','--stream-drop-inset'])row.style.removeProperty(k);row.removeAttribute('aria-hidden');this.track.append(row)}
 private renderFrame(frame:ProjectionFrame,follow:boolean){this.programmatic=true;try{this.extent.style.height=frame.logicalExtent+'px';if(follow)this.track.scrollTop=frame.logicalScrollTop;for(const row of frame.rows){const record=this.presented[row.index];if(record?.id===row.key)this.node(record)}this.visible=applyVisibleProjection(this.nodes,this.visible,frame,this.track.scrollTop);this.scrollbar?.refresh()}finally{this.programmatic=false}}
 private paint(follow:boolean){if(this.closed)return;if(follow)this.following=true;this.returnMoving();const m=this.options.measure(),records=this.presented.map(r=>r.id),top=follow?Math.max(0,records.length*ROW_HEIGHT-m.height):this.track.scrollTop;
  this.renderFrame(projectConveyor({records,height:m.height,metrics:m.metrics,logicalScrollTop:top}),follow);
 }
 private paintLive(frame:LiveProjection,record:T,live:boolean){
  this.track.dataset.streamOrigin=live?'live':'history';this.track.dataset.streamPhase=frame.motion;this.track.dataset.eventKey=record.id;this.renderFrame(frame,true);
  if(!frame.drop){if(this.moving){this.returnMoving();this.renderFrame(frame,true)}return}
  const d=frame.drop,row=this.node(record);if(this.moving!==row){this.returnMoving();this.moving=row;row.classList.add('projected-conveyor-drop');row.setAttribute('aria-hidden','true');this.track.ownerDocument.body.append(row)}
  row.dataset.streamPhase=d.phase;row.style.left=d.left+'px';row.style.top=d.top+'px';row.style.width=d.width+'px';row.style.height=d.height+'px';row.style.opacity=String(d.opacity);row.style.setProperty('--stream-text-opacity',String(d.textOpacity));row.style.setProperty('--stream-font-size',d.fontSize+'px');row.style.setProperty('--stream-icon-size',d.iconSize+'px');row.style.setProperty('--stream-strip-percent',d.stripPercent+'%');row.style.setProperty('--stream-ink-percent',d.inkPercent+'%');row.style.setProperty('--stream-icon-opacity',String(d.iconOpacity));row.style.setProperty('--stream-drop-radius',d.shapeRadius+'px');row.style.setProperty('--stream-drop-inset',d.stripInset+'px');
 }
 private reconcile(){const retained=new Set(this.real.map(r=>r.id));for(const [key,node] of this.nodes)if(!retained.has(key)){node.remove();this.nodes.delete(key)}}
 private nearBottom(){return this.track.scrollHeight-this.track.clientHeight-this.track.scrollTop<=2}
 private interrupt(follow:boolean){
  // The visible logical anchor belongs to an actual record, not the tail
  // array index. Initial history entrance only presented the recent tail;
  // switching to the complete canonical history must not jump to oldest.
  const before=this.track.scrollTop,index=Math.min(this.presented.length-1,Math.floor(before/ROW_HEIGHT)),anchor=index>=0?this.presented[index]?.id:undefined,offset=index>=0?before-index*ROW_HEIGHT:0;
  this.generation++;this.controller?.abort();this.controller=undefined;this.queue=[];this.presented=this.real.slice();this.returnMoving();this.track.removeAttribute('data-stream-phase');this.track.removeAttribute('data-stream-origin');this.track.removeAttribute('data-event-key');this.reconcile();this.following=follow;this.paint(follow);
  if(!follow){const target=anchor===undefined?-1:this.presented.findIndex(r=>r.id===anchor);this.track.scrollTop=target>=0?target*ROW_HEIGHT+offset:before;this.paint(false)}
 }
 private scroll=()=>{if(this.programmatic)return;if(this.view.performance.now()<=this.ownerUntil)this.following=this.nearBottom();if(!this.running)this.paint(false)};
 private visibility=()=>{if(this.view.document.visibilityState!=='hidden')return;this.cancelWheel();this.ownerUntil=0;if(this.running||this.queue.length)this.interrupt(this.following)};
 private cancelWheel(){if(this.wheelFrame!==undefined)this.view.cancelAnimationFrame(this.wheelFrame);this.wheelFrame=undefined;this.wheelTarget=undefined}
 private owner=(event:Event)=>{if(!event.isTrusted)return;this.ownerUntil=this.view.performance.now()+2000;this.cancelWheel();if(this.running||this.queue.length)this.interrupt(false)};
 private wheel=(event:WheelEvent)=>{if(!event.isTrusted||!event.deltaY||Math.abs(event.deltaX)>Math.abs(event.deltaY))return;this.ownerUntil=this.view.performance.now()+2000;if(event.deltaY<0)this.following=false;if(this.running||this.queue.length)this.interrupt(false);const max=Math.max(0,this.track.scrollHeight-this.track.clientHeight);if(!max)return;const start=this.track.scrollTop,unit=event.deltaMode===1?ROW_HEIGHT:event.deltaMode===2?this.track.clientHeight:1,delta=Math.max(-this.track.clientHeight*3,Math.min(this.track.clientHeight*3,event.deltaY*unit)),pending=this.wheelTarget??start,base=(pending-start)*delta<0?start:pending,target=Math.max(0,Math.min(max,base+delta));if(Math.abs(target-start)<.01)return;event.preventDefault();this.cancelWheel();if(this.reduced()){this.track.scrollTop=target;this.paint(false);this.following=this.nearBottom();return}this.wheelTarget=target;const began=this.view.performance.now();const tick=(now:number)=>{const t=Math.max(0,Math.min(1,(now-began)/260)),p=t*t*(3-2*t);this.track.scrollTop=start+(target-start)*p;this.paint(false);if(t<1)this.wheelFrame=this.view.requestAnimationFrame(tick);else {this.following=this.nearBottom();this.cancelWheel()}};this.wheelFrame=this.view.requestAnimationFrame(tick)};
 private key=(event:KeyboardEvent)=>{if(['ArrowUp','ArrowDown','PageUp','PageDown','Home','End',' '].includes(event.key))this.owner(event)};
 setBaseline(records:readonly T[],opts:{animateEntrance?:boolean}={}):boolean{
  if(this.closed||records.length>100000||new Set(records.map(r=>r.id)).size!==records.length||records.some(r=>typeof r.id!=='string'||!r.id||r.id.length>256))return false;
  this.cancelWheel();this.ownerUntil=0;this.interrupt(false);this.following=true;this.real=records.slice();this.reconcile();const measured=this.options.measure(),slots=Math.max(0,Math.floor(measured.height/ROW_HEIGHT));
  if(!opts.animateEntrance||this.reduced()||this.view.document.visibilityState==='hidden'||!slots||!records.length){this.presented=this.real.slice();this.paint(true);return true}
  // Only actual last visible history records enter; the complete durable
  // baseline is restored on completion/owner interruption. No drop or live
  // attribution for archived history.
  this.presented=[];this.queue=this.real.slice(-slots).map(record=>({record,allowDrop:false}));this.paint(true);void this.drain();return true;
 }
 /** Append EXACT already admitted live receipt in existing host order. */
 append(record:T,admittedEventKey:string):boolean{
  if(this.closed||record.id!==admittedEventKey||!record.id||record.id.length>256||this.real.length>=100000||this.real.some(r=>r.id===record.id))return false;
  const follow=this.following&&this.wheelFrame===undefined&&!this.scrollbar?.isDragging&&(!!this.controller||this.nearBottom());this.real.push(record);if(this.reduced()||this.view.document.visibilityState==='hidden'||!follow){this.interrupt(follow);return true}
  this.queue.push({record,allowDrop:true});void this.drain();return true;
 }
 private async drain(){if(this.running||this.closed)return;this.running=true;const generation=this.generation;let carryIn=false;try{
  while(!this.closed&&generation===this.generation&&this.queue.length){if(this.view.document.visibilityState==='hidden'||this.reduced()){this.interrupt(this.following);break}const entry=this.queue.shift()!,record=entry.record,previous=this.presented,after=[...previous,record],plan=prepareAppend(previous.map(r=>r.id),after.map(r=>r.id),record.id);if(!plan){this.interrupt(false);break}
   const controller=new AbortController();this.controller=controller;this.presented=after;this.node(record);const m=this.options.measure(),source=entry.allowDrop?this.options.source?.(record):undefined;
   // The admitted source is sampled once at departure. A refreshed task card
   // may move or rerender while its real receipt is already in flight; only
   // destination geometry invalidation, owner input or disposal interrupts it.
   let carryOut=false;const completed=await this.roller.run(plan,controller.signal,(stage,_plan,elapsed)=>{
    if(generation!==this.generation||this.closed){controller.abort();return}const current=this.options.measure();if(Math.abs(current.height-m.height)>1||!sameRect(current.plane,m.plane)||Math.abs(current.metrics.centerOffset-m.metrics.centerOffset)>1||Math.abs(current.metrics.topOffset-m.metrics.topOffset)>1||Math.abs(current.metrics.contentWidth-m.metrics.contentWidth)>1){controller.abort();return}
    this.paintLive(projectLive({records:plan.records,append:plan,height:m.height,metrics:m.metrics,logicalScrollTop:this.track.scrollTop},elapsed,m.plane,source,stage),record,entry.allowDrop);carryOut=stage.carryOut===true;
   },this.reduced(),{carryIn,hasNext:()=>this.queue.length>0});if((!completed||controller.signal.aborted)&&generation===this.generation){this.interrupt(this.following);break}
   if(generation!==this.generation)break;carryIn=carryOut;this.returnMoving();
  }
  if(generation===this.generation&&!this.closed){this.presented=this.real.slice();this.reconcile();this.paint(true);this.track.removeAttribute('data-stream-phase');this.track.removeAttribute('data-stream-origin');this.track.removeAttribute('data-event-key')}
 }finally{this.running=false;this.controller=undefined;if(!this.closed&&this.queue.length)void this.drain()}}
 dispose(){if(this.closed)return;this.closed=true;this.cancelWheel();this.controller?.abort();this.observer?.disconnect();this.scrollbar?.dispose();this.returnMoving();this.track.removeEventListener('scroll',this.scroll);this.track.removeEventListener('wheel',this.wheel);this.track.removeEventListener('pointerdown',this.owner);this.track.removeEventListener('keydown',this.key);this.view.document.removeEventListener('visibilitychange',this.visibility);for(const n of this.nodes.values())n.remove();this.nodes.clear();this.visible.clear();this.extent.remove();this.track.classList.remove('projected-conveyor');this.track.removeAttribute('data-stream-phase');this.track.removeAttribute('data-stream-origin');this.track.removeAttribute('data-event-key')}
}
export {boardReservation,ROLL_MS};
