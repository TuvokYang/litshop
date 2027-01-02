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
