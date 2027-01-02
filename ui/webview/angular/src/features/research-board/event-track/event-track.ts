import {afterNextRender,afterRenderEffect,ChangeDetectionStrategy,Component,DestroyRef,effect,ElementRef,inject,input,signal,untracked,viewChild} from '@angular/core';
import type {BoardGraphProjection} from '../../../../../src/research-board-shell.js';
import type {ConveyorMeasurement} from '../../../../../src/projected-conveyor.js';
import {EventTrackStore} from './event-track-store.js';

@Component({
 selector:'lit-board-event-track',standalone:true,providers:[EventTrackStore],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./event-track.html',
 host:{'[style.height.px]':'store.reservation().planeHeight','[style.flex-basis.px]':'store.reservation().planeHeight','[hidden]':'!store.reservation().planeHeight','(document:visibilitychange)':'visibilityChanged()'},
 styles:':host {display:block; flex-grow:0; flex-shrink:0; min-height:0; width:100%;} :host([hidden]){display:none}',
})
export class EventTrack{
 readonly availableHeight=input.required<number>();
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 readonly reducedMotion=input(false);
 protected readonly store=inject(EventTrackStore);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 private readonly plane=viewChild<ElementRef<HTMLElement>>('plane');
 private readonly track=viewChild<ElementRef<HTMLElement>>('track');
 private readonly systemReduced=signal(false);
 constructor(){
  effect(()=>{const available=this.availableHeight(),reduced=this.reducedMotion()||this.systemReduced(),locale=this.locale();untracked(()=>this.store.setViewport(available,reduced,locale));});
  const destroy=inject(DestroyRef);
  afterNextRender(()=>{
   const win=this.root.ownerDocument.defaultView;
   if(!win)return;
   const media=win.matchMedia?.('(prefers-reduced-motion: reduce)');
   if(media){const update=()=>this.systemReduced.set(media.matches);update();media.addEventListener('change',update);destroy.onDestroy(()=>media.removeEventListener('change',update));}
   if(typeof ResizeObserver!=='undefined'){
    const observer=new ResizeObserver(()=>{const m=this.measure();if(m)this.store.measure(m);});
    observer.observe(this.root);destroy.onDestroy(()=>observer.disconnect());
   }
  });
  afterRenderEffect({
   earlyRead:()=>{this.store.reservation();const scrollTop=this.store.scrollTop(),track=this.track()?.nativeElement,m=this.measure();return {m,track,scrollTop};},
   write:read=>{const {m,track,scrollTop}=read();if(m)this.store.measure(m);if(track&&Math.abs(track.scrollTop-scrollTop)>.5)track.scrollTop=scrollTop;},
  });
 }
 /** Only an authentic owner-provided event batch and exact graph projection. */
 applyBatch(raw:unknown,view:BoardGraphProjection,options?:{animateEntrance?:boolean}):boolean{return this.store.apply(raw,view,options);}
 private measure():ConveyorMeasurement|undefined{
  const plane=this.plane()?.nativeElement,track=this.track()?.nativeElement,win=this.root.ownerDocument.defaultView;
  if(!plane||!track||!win)return;
  const bounds=plane.getBoundingClientRect(),tr=track.getBoundingClientRect(),outerStyle=win.getComputedStyle(plane),style=win.getComputedStyle(track);
  const gap=Number.parseFloat(outerStyle.paddingBottom)||0,left=Number.parseFloat(style.paddingLeft)||0,right=Number.parseFloat(style.paddingRight)||0;
  const contentWidth=Math.max(0,track.clientWidth-left-right),contentLeft=tr.left+track.clientLeft+left,contentTop=tr.top+track.clientTop,height=track.clientHeight,planeHeight=Math.max(0,bounds.height-gap);
  return {height,plane:{left:bounds.left,top:bounds.top,width:bounds.width,height:planeHeight},metrics:{planeWidth:bounds.width,planeHeight,contentWidth,centerOffset:contentLeft+contentWidth/2-bounds.left-bounds.width/2,topOffset:contentTop-bounds.top}};
 }
 protected nativeScroll(e:Event):void{if(e.isTrusted&&e.target instanceof HTMLElement)this.store.nativeScroll(e.target.scrollTop);}
 protected pointerOwner(e:PointerEvent):void{if(e.isTrusted)this.store.interruptOwner();}
 protected visibilityChanged():void{if(this.root.ownerDocument.visibilityState==='hidden')this.store.visibilityHidden();}
 protected wheel(e:WheelEvent):void{if(e.isTrusted&&Math.abs(e.deltaY)>=Math.abs(e.deltaX)&&this.store.wheel(e.deltaY,e.deltaMode))e.preventDefault();}
 protected key(e:KeyboardEvent):void{if(!e.isComposing&&e.isTrusted&&this.store.key(e.key,e.shiftKey))e.preventDefault();}
 private point(e:PointerEvent):{x:number;y:number}|undefined{
  if(!(e.currentTarget instanceof SVGSVGElement))return;const rect=e.currentTarget.getBoundingClientRect(),viewBox=e.currentTarget.viewBox.baseVal;
  if(!rect.width||!rect.height)return;
  return {x:(e.clientX-rect.left)*viewBox.width/rect.width,y:(e.clientY-rect.top)*viewBox.height/rect.height};
 }
 protected railStart(e:PointerEvent):void{
  if(!e.isTrusted||e.button!==0||!(e.currentTarget instanceof SVGSVGElement))return;
  const point=this.point(e),thumb=e.target instanceof SVGElement&&e.target.classList.contains('projected-slanted-thumb-hit');
  if(point&&this.store.startRail(e.pointerId,point,thumb)){
   e.preventDefault();e.currentTarget.focus({preventScroll:true});
   try{e.currentTarget.setPointerCapture(e.pointerId);}catch{this.store.releaseRail(e.pointerId);}
  }
 }
 protected railMove(e:PointerEvent):void{if(e.isTrusted){const point=this.point(e);if(point&&this.store.moveRail(e.pointerId,point))e.preventDefault();}}
 protected railEnd(e:PointerEvent):void{if(this.store.releaseRail(e.pointerId)&&e.currentTarget instanceof SVGSVGElement&&e.currentTarget.hasPointerCapture(e.pointerId))e.currentTarget.releasePointerCapture(e.pointerId);}
}
