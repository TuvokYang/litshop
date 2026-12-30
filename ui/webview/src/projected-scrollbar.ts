/** Actual logical scrollbar displayed along the OUTSIDE of the perspective
 * plane's right sloping edge. The same monotone depth mapping controls thumb
 * endpoints and inverse pointer projection. No synthetic record or new scroll
 * state: real scrollTop remains the sole authority. */
const CURVE=1.04,HIT_RADIUS=6,INSET=HIT_RADIUS+.5,NORMAL_OFFSET=6.2;
const clamp=(v:number,a:number,b:number)=>Math.max(a,Math.min(b,v));
const unit=(v:number)=>clamp(Number.isFinite(v)?v:0,0,1);
const forward=(t:number)=>Math.expm1(CURVE*unit(t))/Math.expm1(CURVE);
const inverse=(v:number)=>Math.log1p(unit(v)*Math.expm1(CURVE))/CURVE;
export interface ScrollRailPoint{x:number;y:number}
export interface ScrollRailGeometry{start:ScrollRailPoint;end:ScrollRailPoint;length:number;slope:number;normalOffset:number;hitRadius:number;thumbStart:ScrollRailPoint;thumbEnd:ScrollRailPoint;thumbFraction:number;startFraction:number;maximum:number;top:number}
function at(g:Pick<ScrollRailGeometry,'start'|'end'>,logical:number):ScrollRailPoint{const t=forward(logical);return {x:g.start.x+(g.end.x-g.start.x)*t,y:g.start.y+(g.end.y-g.start.y)*t}}
export function slantedScrollbarGeometry(width:number,height:number,contentHeight:number,viewportHeight:number,scrollTop:number):ScrollRailGeometry|undefined{
 if(![width,height,contentHeight,viewportHeight,scrollTop].every(Number.isFinite)||width<=0||height<=0||viewportHeight<=0||contentHeight<=viewportHeight+.5)return;
 const maximum=contentHeight-viewportHeight,slope=.33*width/height; // exact 67% → 100% right side
 // Parallel line offset outside the row plane. The row width contract leaves
 // at least 4px horizontal side clearance; the 6.2px outward normal
 // offset keeps even the full transparent 12px hit area outside the plane.
 const norm=Math.hypot(1,slope),horizontalOffset=NORMAL_OFFSET*norm,edgeX=(y:number)=>.67*width+slope*y+horizontalOffset;
 const y0=Math.max(INSET,(INSET-.67*width-horizontalOffset)/slope),y1=Math.min(height-INSET,(width-INSET-.67*width-horizontalOffset)/slope);
 if(y1<=y0)return;
 const start={x:edgeX(y0),y:y0},end={x:edgeX(y1),y:y1},length=Math.hypot(end.x-start.x,end.y-start.y);
 if(length<30)return; // no falsely interactive sliver on impossibly narrow panes
 // Minimum near/far visual length is 13px, enforced in logical space so the
 // inverse remains exact. Thumb grows towards the foreground naturally.
 const minFraction=inverse(Math.min(.45,13/length)),thumbFraction=clamp(viewportHeight/contentHeight,minFraction,.98),top=clamp(scrollTop,0,maximum),startFraction=top/maximum*(1-thumbFraction);
 const g={start,end,length,slope,normalOffset:NORMAL_OFFSET,hitRadius:HIT_RADIUS,thumbFraction,startFraction,maximum,top};
 return {...g,thumbStart:at(g,startFraction),thumbEnd:at(g,startFraction+thumbFraction)};
}
/** Pointer position projected onto the actual diagonal's tangent (not its
 * y coordinate); inverse depth transform gives the exact logical fraction. */
export function slantedScrollbarFraction(g:ScrollRailGeometry,p:ScrollRailPoint):number{
 const dx=g.end.x-g.start.x,dy=g.end.y-g.start.y;return inverse(((p.x-g.start.x)*dx+(p.y-g.start.y)*dy)/(g.length*g.length));
}
export function slantedScrollbarOffset(g:ScrollRailGeometry,p:ScrollRailPoint,anchor:number):number{
 return clamp((slantedScrollbarFraction(g,p)-anchor)/(1-g.thumbFraction),0,1)*g.maximum;
}
export interface ScrollbarMetrics{width:number;height:number;contentHeight:number;viewportHeight:number;scrollTop:number}
export interface SlantedScrollbarOptions{begin(event:Event):void;setOffset(offset:number):void;wheel(event:WheelEvent):void;metrics():ScrollbarMetrics}
const SVG='http://www.w3.org/2000/svg';let identifier=0;
export class SlantedScrollbar{
 private readonly root:SVGSVGElement;private readonly rail:SVGLineElement;private readonly thumb:SVGLineElement;private readonly hit:SVGLineElement;private readonly thumbHit:SVGLineElement;private geometry?:ScrollRailGeometry;private drag?:{id:number;anchorRatio:number};private closed=false;
 constructor(private readonly track:HTMLElement,private readonly host:HTMLElement,private readonly options:SlantedScrollbarOptions){
  const doc=track.ownerDocument;this.root=doc.createElementNS(SVG,'svg');this.root.setAttribute('class','projected-slanted-scrollbar');this.root.setAttribute('role','scrollbar');this.root.setAttribute('preserveAspectRatio','none');this.root.setAttribute('aria-orientation','vertical');this.root.setAttribute('aria-label',doc.documentElement.lang?.startsWith('zh')?'滚动':'Scroll');this.root.setAttribute('aria-valuemin','0');
  if(!track.id)track.id='litshop-conveyor-scroll-'+(++identifier);this.root.setAttribute('aria-controls',track.id);
  const line=(name:string)=>{const l=doc.createElementNS(SVG,'line');l.setAttribute('class',name);return l};
  this.rail=line('projected-slanted-rail');this.thumb=line('projected-slanted-thumb');this.hit=line('projected-slanted-hit');this.thumbHit=line('projected-slanted-thumb-hit');this.root.append(this.rail,this.thumb,this.hit,this.thumbHit);host.append(this.root);
  this.root.addEventListener('pointerdown',this.down);this.root.addEventListener('pointermove',this.move);this.root.addEventListener('pointerup',this.up);this.root.addEventListener('pointercancel',this.up);this.root.addEventListener('lostpointercapture',this.up);this.root.addEventListener('keydown',this.key);this.root.addEventListener('wheel',this.wheel,{passive:false});this.refresh();
 }
 get isDragging(){return !!this.drag}
 refresh(){if(this.closed)return;const m=this.options.metrics(),g=slantedScrollbarGeometry(m.width,m.height,m.contentHeight,m.viewportHeight,m.scrollTop);this.geometry=g;
  if(!g){this.root.setAttribute('data-unavailable','true');this.root.setAttribute('tabindex','-1');this.root.setAttribute('aria-hidden','true');this.release();return}
  this.root.removeAttribute('data-unavailable');this.root.removeAttribute('aria-hidden');this.root.setAttribute('tabindex','0');this.root.setAttribute('viewBox',`0 0 ${m.width} ${m.height}`);this.root.setAttribute('aria-valuemax',String(Math.round(g.maximum)));this.root.setAttribute('aria-valuenow',String(Math.round(g.top)));
  const set=(el:SVGLineElement,a:ScrollRailPoint,b:ScrollRailPoint)=>{el.setAttribute('x1',String(a.x));el.setAttribute('y1',String(a.y));el.setAttribute('x2',String(b.x));el.setAttribute('y2',String(b.y))};set(this.rail,g.start,g.end);set(this.hit,g.start,g.end);set(this.thumb,g.thumbStart,g.thumbEnd);set(this.thumbHit,g.thumbStart,g.thumbEnd);
 }
 private point(event:PointerEvent):ScrollRailPoint|undefined{const box=this.root.getBoundingClientRect(),m=this.options.metrics();if(!box.width||!box.height)return;return {x:(event.clientX-box.left)*m.width/box.width,y:(event.clientY-box.top)*m.height/box.height}}
 private down=(event:PointerEvent)=>{if(!event.isTrusted||event.button!==0||!this.geometry||this.drag)return;const thumb=event.target===this.thumbHit||event.target===this.thumb;event.preventDefault();this.options.begin(event);this.refresh();const g=this.geometry,p=this.point(event);if(!g||!p)return;const fraction=slantedScrollbarFraction(g,p),anchor=thumb?clamp(fraction-g.startFraction,0,g.thumbFraction):g.thumbFraction/2;this.drag={id:event.pointerId,anchorRatio:anchor/g.thumbFraction};this.root.setAttribute('data-dragging','true');this.root.focus({preventScroll:true});try{this.root.setPointerCapture(event.pointerId)}catch{this.release();return}if(!thumb)this.options.setOffset(slantedScrollbarOffset(g,p,anchor))};
 private move=(event:PointerEvent)=>{if(!event.isTrusted||this.drag?.id!==event.pointerId||!this.geometry)return;const p=this.point(event);if(p){event.preventDefault();this.options.setOffset(slantedScrollbarOffset(this.geometry,p,this.drag.anchorRatio*this.geometry.thumbFraction))}};
 private up=(event:PointerEvent)=>{if(this.drag?.id===event.pointerId)this.release()};
 private release(){const d=this.drag;this.drag=undefined;this.root.removeAttribute('data-dragging');if(d)try{if(this.root.hasPointerCapture(d.id))this.root.releasePointerCapture(d.id)}catch{/* detached */}}
 private wheel=(event:WheelEvent)=>{if(event.isTrusted)this.options.wheel(event)};
 private key=(event:KeyboardEvent)=>{if(!event.isTrusted||!this.geometry||!['ArrowDown','ArrowRight','ArrowUp','ArrowLeft','PageDown','PageUp','Home','End',' '].includes(event.key))return;event.preventDefault();this.options.begin(event);this.refresh();const g=this.geometry;if(!g)return;const h=this.options.metrics().viewportHeight,k=event.key,delta=['ArrowDown','ArrowRight'].includes(k)?24:['ArrowUp','ArrowLeft'].includes(k)?-24:k==='PageDown'||k===' '&&!event.shiftKey?h:-h;this.options.setOffset(k==='Home'?0:k==='End'?g.maximum:clamp(g.top+delta,0,g.maximum))};
 dispose(){if(this.closed)return;this.closed=true;this.release();this.root.remove();}
}
