import {afterRenderEffect,ChangeDetectionStrategy,Component,Directive,ElementRef,effect,inject,input,viewChild,untracked,type OnDestroy} from '@angular/core';
import type {BoardGraphProjection} from '../../../../../src/research-board-shell.js';
import type {TaskCardDetailLoader} from '../../../../../src/task-card-hover.js';
import {BoardHoverDetailStore,type BoardHoverContext} from './hover-detail-store.js';

@Component({
 selector:'lit-board-hover-detail',standalone:true,changeDetection:ChangeDetectionStrategy.OnPush,providers:[BoardHoverDetailStore],
 templateUrl:'./hover-detail.component.html',styleUrl:'./hover-detail.component.css',
 host:{'(document:keydown.escape)':'close()','(window:resize)':'close()','(window:scroll)':'viewportScroll($event)'},
})
export class BoardHoverDetailComponent {
 readonly projection=input.required<BoardGraphProjection>();readonly locale=input<'zh-CN'|'en-US'>('zh-CN');readonly loadDetails=input<TaskCardDetailLoader>();
 protected readonly store=inject(BoardHoverDetailStore);private readonly panel=viewChild<ElementRef<HTMLElement>>('panel');
 private readonly context=():BoardHoverContext=>({projection:this.projection(),locale:this.locale(),loadDetails:this.loadDetails()});
 constructor(){
  effect(()=>{const context=this.context();untracked(()=>this.store.update(context));});
  // Render a real Angular-owned top-layer popover where supported; positioning
  // is measured after render, independent of the board's transform/clip.
  afterRenderEffect({write:()=>{const el=this.panel()?.nativeElement;if(el&&typeof el.showPopover==='function')el.showPopover();return el;},read:el=>{const p=el();if(p){const height=p.getBoundingClientRect().height;untracked(()=>this.store.reposition(height));}}});
 }
 enter(nodeId:string,anchor:HTMLElement,source:'pointer'|'focus'){this.store.enter(nodeId,anchor,source,this.context);}
 leave(anchor:HTMLElement,source:'pointer'|'focus'){this.store.leaveAnchor(anchor,source);}
 detach(anchor:HTMLElement){this.store.detach(anchor);}
 describedBy(anchor:HTMLElement){return this.store.anchor()===anchor&&this.store.view()?this.store.id:null;}
 closeAnchor(anchor:HTMLElement){return this.store.dismissAnchor(anchor);}
 close(){this.store.close();}
 protected viewportScroll(event:Event){const p=this.panel()?.nativeElement;if(!(event.target instanceof Node)||!p?.contains(event.target))this.close();}
}

/** Bind existing Angular task card button without adding nested buttons or DOM. */
@Directive({selector:'[litBoardHover]',standalone:true,host:{
 '(pointerenter)':'enter("pointer")','(pointerleave)':'leave("pointer")','(focus)':'enter("focus")','(blur)':'leave("focus")',
 '(pointerdown)':'dismiss()','(keydown.escape)':'escape($event)','[attr.aria-describedby]':'owner().describedBy(el)',
}})
export class BoardHoverAnchorDirective implements OnDestroy{
 readonly owner=input.required<BoardHoverDetailComponent>({alias:'litBoardHover'});readonly hoverNodeId=input.required<string>();
 protected readonly el=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 protected enter(source:'pointer'|'focus'){this.owner().enter(this.hoverNodeId(),this.el,source);}
 protected leave(source:'pointer'|'focus'){this.owner().leave(this.el,source);}
 protected dismiss(){this.owner().closeAnchor(this.el);}
 protected escape(event:Event){if(this.owner().closeAnchor(this.el))event.stopPropagation();}
 ngOnDestroy(){this.owner().detach(this.el);}
}
