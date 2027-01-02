import {afterNextRender, ChangeDetectionStrategy, Component, DestroyRef, effect, ElementRef, inject, input, output, untracked, viewChild} from '@angular/core';
import type {BoardGraphProjection} from '../../../../src/research-board-shell.js';
import type {BoardStreamRecord} from '../../../../src/research-board-events.js';
import {BoardSignalOverlayComponent} from './signal-overlay';
import {BoardHoverDetailComponent,BoardHoverAnchorDirective} from './hover-detail';
import type {TaskCardDetailLoader} from '../../../../src/task-card-hover.js';
import {ResearchBoardCard} from './research-board-card.js';
import {ResearchGraphStore,type BoardCardView,type BoardSelection,type BoardLocale} from './research-graph-store.js';

@Component({
  selector:'lit-research-graph', standalone:true, imports:[ResearchBoardCard,BoardSignalOverlayComponent,BoardHoverDetailComponent,BoardHoverAnchorDirective], providers:[ResearchGraphStore],
  changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./research-graph.html',
  host:{'class':'research-board-scroll','tabindex':'0','[attr.aria-label]':'store.aria()',
    '[class.board-panning]':'store.panning()','[attr.data-partial]':'store.partial()',
    '(pointerdown)':'startPan($event)','(pointermove)':'movePan($event)','(pointerup)':'releasePan($event)',
    '(pointercancel)':'releasePan($event)','(lostpointercapture)':'releasePan($event)','(wheel)':'wheel($event)','(keydown)':'keyboard($event)'},
  styles:':host{display:block}',
})
export class ResearchGraph{
  readonly projection=input.required<BoardGraphProjection>();
  readonly locale=input<BoardLocale>('zh-CN');
  readonly detailLoader=input<TaskCardDetailLoader>();
  private readonly hover=viewChild(BoardHoverDetailComponent);
  readonly selectedTask=output<BoardSelection>();
  protected readonly store=inject(ResearchGraphStore);
  private readonly signalOverlay=viewChild<BoardSignalOverlayComponent>('signals');
  animateSignal(record:BoardStreamRecord,abort:AbortSignal):Promise<boolean>{return this.signalOverlay()?.animate(record,abort)??Promise.resolve(false);}
  private readonly el=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
  constructor(){
    effect(()=>{const projection=this.projection(),locale=this.locale();untracked(()=>this.store.update(projection,locale));});
    const destroy=inject(DestroyRef);
    afterNextRender(()=>{
      const resize=()=>this.store.resize({width:this.el.clientWidth,height:this.el.clientHeight});
      resize();
      if(typeof ResizeObserver!=='undefined'){
        const observer=new ResizeObserver(resize);observer.observe(this.el);
        destroy.onDestroy(()=>observer.disconnect());
      }
    });
  }
  protected select(card:BoardCardView):void{
    this.hover()?.close();const target=this.store.select(card,this.projection(),performance.now());if(target)this.selectedTask.emit(target);
  }
  protected startPan(e:PointerEvent):void{
    if(e.button!==0||!(e.target instanceof Element)||e.target.closest('button,[data-no-pan]'))return;
    this.hover()?.close();this.store.startPan(e.pointerId,e.clientX,e.clientY);
    this.el.setPointerCapture(e.pointerId);
  }
  protected movePan(e:PointerEvent):void{if(this.store.movePan(e.pointerId,e.clientX,e.clientY))e.preventDefault();}
  protected releasePan(e:PointerEvent):void{
    if(this.store.releasePan(e.pointerId,performance.now())&&this.el.hasPointerCapture(e.pointerId))this.el.releasePointerCapture(e.pointerId);
  }
  protected wheel(e:WheelEvent):void{
    if(e.target instanceof Element&&e.target.closest('.research-board-viewport-controls,[data-board-hover-detail]'))return;
    this.hover()?.close();const rect=this.el.getBoundingClientRect();
    if(this.store.wheel(e.clientX-rect.left,e.clientY-rect.top,e.deltaY,e.deltaMode))e.preventDefault();
  }
  protected keyboard(e:KeyboardEvent):void{if(e.target===this.el&&this.store.key(e.key))e.preventDefault();}
}
