/** Independent recovery checkpoint for the previously verified Litshop 289edd1
 * stream component. Exact real record identities are supplied by the existing
 * journal/BoardPlayback fence. This module neither admits new events nor reads
 * files, clocks, provider data or networks. It never creates synthetic rows. */
export const ROW_HEIGHT=24,STREAM_BOTTOM_GAP=6,MAX_DEPTH=8;
export const RESERVE_MS=380,ROLL_MS=720;
export const COMPRESS_MS=RESERVE_MS,FILL_MS=ROLL_MS;
const clamp=(n:number,lo:number,hi:number)=>Math.max(lo,Math.min(hi,n));
const finite=(n:number)=>Number.isFinite(n)?n:0;
const eased=(t:number)=>{const q=clamp(finite(t),0,1);return q*q*(3-2*q)};
export interface PlaneMetrics {planeWidth:number;planeHeight:number;contentWidth:number;centerOffset:number;topOffset:number}
export interface ProjectedRecord {key:string;index:number;top:number;height:number;width:number;fontSize:number;iconSize:number;inkPercent:number;iconOpacity:number;stripPercent:number;opacity:number;textOpacity:number;depth:number;front:boolean}
export interface ConveyorStage {phase:'roll'|'settled',advance:number,fill:number}
export const restStage:ConveyorStage={phase:'settled',advance:0,fill:0};
/** A single monotone continuous transform governs both interval boundaries. */
export function projectY(logical:number,height:number){return height>0?height*Math.expm1(1.04*clamp(logical/height,0,1))/Math.expm1(1.04):0}
export function containedWidth(rowTop:number,m:PlaneMetrics){
 const H=Math.max(1,finite(m.planeHeight)),p=clamp((finite(rowTop)+finite(m.topOffset))/H,0,1),W=Math.max(0,finite(m.planeWidth)),c=Math.max(0,finite(m.contentWidth));
 return Math.max(0,Math.min(c,W*(.34+.66*p)-8-2*Math.abs(finite(m.centerOffset))));
}
export function stageAt(elapsedMs:number):ConveyorStage{
 const elapsed=Math.max(0,finite(elapsedMs)),advance=eased(elapsed/ROLL_MS);
 return {phase:elapsed>=ROLL_MS?'settled':'roll',advance,fill:advance};
}
export interface AppendPlan {readonly preceding:readonly string[];readonly records:readonly string[];readonly eventKey:string}
/** Exact identity enforcement, NOT a grant to invent or approve events. The
 * caller must first admit verified receipt using existing durable fence. */
export function prepareAppend(preceding:readonly string[],records:readonly string[],admittedEventKey:string):AppendPlan|undefined{
 if(!admittedEventKey||admittedEventKey.length>256||records.length!==preceding.length+1||records.length>100000||records.at(-1)!==admittedEventKey||new Set(records).size!==records.length||records.some(k=>typeof k!=='string'||!k||k.length>256)||preceding.some((key,i)=>records[i]!==key))return;
 return Object.freeze({preceding:Object.freeze([...preceding]),records:Object.freeze([...records]),eventKey:admittedEventKey});
}
export interface ProjectionInput {records:readonly string[];logicalScrollTop:number;height:number;metrics:PlaneMetrics;rowHeight?:number;append?:AppendPlan;stage?:ConveyorStage}
export interface ProjectionFrame {rows:ProjectedRecord[];logicalExtent:number;logicalScrollTop:number;phase?:ConveyorStage['phase'];eventKey?:string}
/** Static, manual wheel, and two-stage live all use this exact same projection.
 * The incoming interval occupies exactly the newly opened front slot while
 * previous records roll on the same continuous projection.
 * The actual feed order is monotonically increasing, and no intervals cross. */
export function projectConveyor(input:ProjectionInput):ProjectionFrame{
 const H=Math.max(0,finite(input.height)),h=Math.max(1,finite(input.rowHeight??ROW_HEIGHT)),records=input.records;
 const append=input.append&&input.stage&&input.append.records.length===records.length&&input.append.records.every((key,i)=>records[i]===key)?input.append:undefined;
 const stage=append?input.stage:undefined,adv=stage?clamp(finite(stage.advance),0,1):0,fill=stage?clamp(finite(stage.fill),0,1):0,oldCount=append?append.preceding.length:records.length,total=oldCount+adv;
 const extent=Math.max(H,total*h),scroll=stage?Math.max(0,extent-H):clamp(finite(input.logicalScrollTop),0,Math.max(0,extent-H)),leading=Math.max(0,H-total*h),rows:ProjectedRecord[]=[];
 if(H>0&&total>0){
  const first=Math.max(0,Math.floor((scroll-leading)/h)),last=oldCount+(append&&adv>0&&fill>0?1:0)-1;
  for(let index=first;index<=Math.min(last,Math.ceil((scroll+H-leading)/h)-1);index++){
   const key=records[index];if(!key)continue;const entering=!!append&&index===oldCount;
   const a=leading+index*h-scroll,b=a+h*(entering?fill:1),top=projectY(a,H),bottom=projectY(b,H),height=bottom-top;if(height<=.0001)continue;
   const near=clamp(b/H,0,1),fontSize=8.5+4.5*near,iconSize=9+6*near;
   const textOpacity=clamp((height-Math.max(fontSize,iconSize)-2)/5,0,1);
   // Partial intervals reveal their own strip first, then whole unskewed text.
   rows.push({key,index,top,height,width:containedWidth(top,input.metrics),fontSize,iconSize,inkPercent:35+65*near,iconOpacity:.52+.48*near,stripPercent:3+7*near,opacity:clamp(height/4,0,1),textOpacity,depth:(1-near)*MAX_DEPTH,front:bottom>=H-.00001});
  }
 }
 return {rows,logicalExtent:extent,logicalScrollTop:scroll,...(stage&&append?{phase:stage.phase,eventKey:append.eventKey}:{})};
}
export interface FrameDriver {now():number;requestFrame(callback:(now:number)=>void):number;cancelFrame(id:number):void}
/** This controller consumes a single reviewed plan at a time. The existing
 * BrowserWorkbench awaits each call before preparing the following receipt;
 * the same true record is rendered in place, not a duplicated moving packet.
 * Abort/reduced motion mean no new visual animation, not deletion or rollback
 * of committed records; caller restores canonical received state/owner anchor. */
export class ConveyorRoll {
 private busy=false;private readonly driver:FrameDriver;
 constructor(driver:FrameDriver){this.driver=driver;}
 run(plan:AppendPlan,signal:AbortSignal,render:(stage:ConveyorStage,plan:AppendPlan,elapsed:number)=>void,reduceMotion=false):Promise<boolean>{
  if(this.busy||signal.aborted||reduceMotion)return Promise.resolve(false);
  this.busy=true;const start=this.driver.now();let id:number|undefined,done=false;
  return new Promise(resolve=>{
   const finish=(ok:boolean)=>{if(done)return;done=true;this.busy=false;if(id!==undefined)this.driver.cancelFrame(id);signal.removeEventListener('abort',cancel);resolve(ok)};
   const cancel=()=>finish(false);signal.addEventListener('abort',cancel,{once:true});
   const tick=(now:number)=>{if(done||signal.aborted){finish(false);return}const stage=stageAt(now-start);try{render(stage,plan,now-start)}catch{finish(false);return}if(signal.aborted){finish(false);return}if(stage.phase==='settled')finish(true);else id=this.driver.requestFrame(tick)};
   tick(start);
  });
 }
}
export interface RowHandle {dataset:{eventKey?:string};style:{setProperty(name:string,value:string):void;removeProperty(name:string):void};setAttribute(name:string,value:string):void;removeAttribute(name:string):void}
const properties=['--stream-row-width','--stream-row-top','--stream-row-height','--stream-ink-percent','--stream-icon-opacity','--stream-font-size','--stream-icon-size','--stream-strip-percent','--stream-row-opacity','--stream-text-opacity'];
/** Update existing DOM nodes only; their data-event-key is immutable. Native
 * scrollTop is merely a logical extent. Pass actual physical scrollTop to
 * place absolute nodes against the corrected viewport coordinate. */
export function applyProjection(nodes:readonly RowHandle[],frame:ProjectionFrame,physicalScrollTop=frame.logicalScrollTop){
 const byKey=new Map(nodes.map(node=>[node.dataset.eventKey,node]));const visible=new Set<string>();
 for(const row of frame.rows){const n=byKey.get(row.key);if(!n)continue;visible.add(row.key);n.setAttribute('data-stream-depth',String(row.depth));n.setAttribute('data-stream-front',String(row.front));const values=[row.width+'px',physicalScrollTop+row.top+'px',row.height+'px',row.inkPercent+'%',String(row.iconOpacity),row.fontSize+'px',row.iconSize+'px',row.stripPercent+'%',String(row.opacity),String(row.textOpacity)];properties.forEach((key,i)=>n.style.setProperty(key,values[i]!));}
 for(const n of nodes)if(n.dataset.eventKey&&!visible.has(n.dataset.eventKey)){n.removeAttribute('data-stream-depth');n.removeAttribute('data-stream-front');for(const k of properties)n.style.removeProperty(k)}
}

export interface Reservation {phase:'reserve'|'ready';available:number;graphHeight:number;planeHeight:number;bottomGap:number;trackHeight:number;empty:boolean;slots:number}
/** On first track opening, actual upper graph flex space smoothly contracts.
 * Message projection remains empty until the reserved plane is fully open.
 * The final gap and whole logical slots are within the strict 20% budget. */
export function boardReservation(availableHeight:number,recordCount:number,elapsed:number):Reservation{
 const available=Math.max(0,finite(availableHeight)),slots=recordCount>0?Math.max(0,Math.floor((available*.2-STREAM_BOTTOM_GAP)/ROW_HEIGHT)):0,target=slots?slots*ROW_HEIGHT+STREAM_BOTTOM_GAP:0,t=eased(elapsed/RESERVE_MS),planeHeight=target*t,bottomGap=slots?STREAM_BOTTOM_GAP*t:0;
 return {phase:t<1?'reserve':'ready',available,graphHeight:available-planeHeight,planeHeight,bottomGap,trackHeight:planeHeight-bottomGap,empty:t<1,slots};
}
export interface StreamRect {left:number;top:number;width:number;height:number}
export interface ActualSource {eventKey:string;card:StreamRect;graph:StreamRect;viewport:StreamRect}
export interface DropGeometry {eventKey:string;left:number;top:number;width:number;height:number;opacity:number;textOpacity:number;phase:'fall'|'unfold';fontSize:number;iconSize:number;stripPercent:number;inkPercent:number;iconOpacity:number}
export interface LiveProjection extends ProjectionFrame {drop?:DropGeometry;motion:'fall'|'unfold'|'roll'|'settled'}
const validRect=(r:StreamRect)=>[r.left,r.top,r.width,r.height].every(Number.isFinite)&&r.width>0&&r.height>0;
const inside=(x:number,y:number,r:StreamRect)=>x>=r.left&&x<=r.left+r.width&&y>=r.top&&y<=r.top+r.height;
const rectInside=(r:StreamRect,outer:StreamRect)=>inside(r.left,r.top,outer)&&inside(r.left+r.width,r.top+r.height,outer);
const lerp=(a:number,b:number,t:number)=>a+(b-a)*t;
/** True drop/roll use the same clock. The source is an actual visible card
 * with exact event key; no source means normal conveyor, not invented motion.
 * During final vertical descent, the SAME admitted record unfolds inside its
 * simultaneously opening front slot. At t=1 its geometry exactly matches
 * the canonical projected row. No duplicate text/row is published. */
export function projectLive(input:Omit<ProjectionInput,'stage'>,elapsed:number,plane:StreamRect,source?:ActualSource):LiveProjection{
 const stage=stageAt(elapsed),append=input.append,H=input.height,m=input.metrics,normal=()=>({...projectConveyor({...input,stage}),motion:stage.phase} as LiveProjection);
 // `plane` is the measured OUTER trapezoid (without the status safety
 // gap). The actual scrolling content may have asymmetric insets/gutters.
 // Require these two descriptions to agree, then derive the true centre and
 // top; never treat an unmeasured outer centre as the canonical row centre.
 const dot=8,contentTop=plane.top+m.topOffset,cx=plane.left+plane.width/2+m.centerOffset;
 if(!append||!source||source.eventKey!==append.eventKey||!validRect(plane)||!validRect(source.card)||!validRect(source.graph)||!validRect(source.viewport)||H<16||![m.centerOffset,m.topOffset,m.contentWidth,m.planeWidth,m.planeHeight].every(Number.isFinite)||Math.abs(plane.width-m.planeWidth)>1||Math.abs(plane.height-m.planeHeight)>1||contentTop<plane.top-.01||contentTop+H>plane.top+plane.height+.01||containedWidth(0,m)<dot||source.card.width<dot||source.card.height<dot)return normal();
 const sx=source.card.left+source.card.width/2,sy=source.card.top+source.card.height-dot/2;
 const origin={left:sx-dot/2,top:sy-dot/2,width:dot,height:dot};
 const destination={left:cx-dot/2,top:contentTop+H-dot,width:dot,height:dot};
 if(!rectInside(origin,source.card)||!rectInside(origin,source.graph)||!rectInside(origin,source.viewport)||!rectInside(destination,plane)||!rectInside(destination,source.viewport)||sy>=contentTop)return normal();
 if(stage.phase==='settled')return normal();
 const t=clamp(finite(elapsed)/ROLL_MS,0,1),handoff=.65,align=.36,slot=(progress:number)=>{const y=projectY(H-ROW_HEIGHT*progress,H);return {top:y,height:H-y}};
 const atContact=slot(eased(handoff)),end=slot(1),contactCenter=contentTop+atContact.top+dot/2,finalCenter=contentTop+end.top+end.height/2;
 // Contact must be earlier than the final vertical destination, with room
 // for the dot; otherwise use normal rolling instead of fake upward fall.
 if(atContact.height<dot||contactCenter>finalCenter||sy>=contactCenter)return normal();
 const old=projectConveyor({...input,stage:{...stage,fill:0}}),activeSlot=slot(stage.advance);
 let x=cx,y=contactCenter,w=dot,h=dot,opacity=.9,textOpacity=0,phase:DropGeometry['phase']='fall';
 if(t<align){const p=eased(t/align);x=lerp(sx,cx,p);y=lerp(sy,sy+(contactCenter-sy)*.45,p)}
 else if(t<handoff){const p=eased((t-align)/(handoff-align));y=lerp(sy+(contactCenter-sy)*.45,contactCenter,p)}
 else {
  phase='unfold';const u=eased((t-handoff)/(1-handoff));y=lerp(contactCenter,finalCenter,u);
  const freeHeight=2*Math.min(y-contentTop-activeSlot.top,contentTop+H-y);h=Math.max(0,Math.min(lerp(dot,end.height,u),freeHeight));
  const top=y-contentTop-h/2;w=Math.min(lerp(dot,containedWidth(end.top,m),u),containedWidth(top,m));
  opacity=lerp(.9,1,u);textOpacity=clamp((h-17)/5,0,1)*clamp((w-50)/60,0,1);
 }
 // The drop is a single real event, with no old-record text crossing. While
 // the tiny transit marker may pass over the board, text appears exclusively
 // in the new, disjoint slot during its vertical arrival and unfolding.
 const drop:DropGeometry={eventKey:append.eventKey,left:x-w/2,top:y-h/2,width:w,height:h,opacity,textOpacity,phase,fontSize:13,iconSize:15,stripPercent:10,inkPercent:100,iconOpacity:1};
 return {...old,drop,motion:phase};
}
