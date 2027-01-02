import {DOCUMENT} from '@angular/common';
import {afterEveryRender,ChangeDetectionStrategy,Component,ElementRef,effect,inject,input,output,untracked,viewChild} from '@angular/core';
import type {BoardGraphProjection} from '../../../../../src/board-projection.js';
import {Icon} from '../../../shared/icon/icon';
import type {BoardLocale,BoardSelection} from '../research-graph-store.js';
import {BoardTaskHistoryStore,type BoardHistoryRow} from './board-task-history-store';

@Component({
 selector:'lit-board-task-history',standalone:true,imports:[Icon],providers:[BoardTaskHistoryStore],
 changeDetection:ChangeDetectionStrategy.OnPush,
 host:{'class':'research-board-history','role':'complementary','[attr.aria-label]':'store.aria()','[hidden]':'!store.visible()'},
 styles:':host{box-sizing:border-box}:host([hidden]){display:none}',
 template:`
  <div class="research-board-history-heading" [attr.title]="store.coverage()">{{store.heading()}}</div>
  <div #list class="research-board-history-list">
   @for(row of store.rows();track row.key){
    <button class="research-board-history-row" type="button" [disabled]="row.disabled" [title]="row.tooltip" [attr.aria-label]="row.tooltip" (click)="select(row)">
     <span class="research-board-history-title">
      @if(row.icon){<img litIcon [src]="row.icon" class="research-board-history-icon">}
      <span class="research-board-history-name">{{row.title}}</span>
     </span>
     <span class="research-board-history-meta">
      <time [attr.datetime]="row.createdIso">{{row.createdLabel}}</time>
      <span class="research-board-history-state" [class]="row.status">{{row.statusLabel}}</span>
     </span>
    </button>
   }
  </div>
 `,
})
export class BoardTaskHistory{
 readonly projection=input.required<BoardGraphProjection>();
 readonly locale=input<BoardLocale>('zh-CN');
 readonly selectedTask=output<BoardSelection>();
 protected readonly store=inject(BoardTaskHistoryStore);
 private readonly doc=inject(DOCUMENT);
 private readonly list=viewChild<ElementRef<HTMLElement>>('list');
 private restore?:{list:HTMLElement;scroll:number;focus:HTMLButtonElement|null};
 constructor(){
  effect(()=>{
   const view=this.projection(),locale=this.locale();
   untracked(()=>{
    const list=this.list()?.nativeElement,active=this.doc.activeElement;
    const focus=active instanceof HTMLButtonElement&&list?.contains(active)&&active.classList.contains('research-board-history-row')?active:null;
    const saved=list?{list,scroll:list.scrollTop,focus}:undefined;
    if(this.store.update(view,locale)&&saved)this.restore=saved;
    else this.restore=undefined;
   });
  });
  afterEveryRender(()=>{
   const saved=this.restore;this.restore=undefined;
   if(!saved||saved.list!==this.list()?.nativeElement||!this.store.visible())return;
   // Angular keeps nodes by exact participant key. On a timestamp reorder
   // some browsers blur the physically moved node. Restore only that same
   // still-live row, never steal another control's focus or focus a removed row.
   const {focus,list,scroll}=saved,active=this.doc.activeElement;
   if(focus&&!focus.disabled&&list.contains(focus)&&active!==focus&&(active===null||active===this.doc.body))focus.focus({preventScroll:true});
   list.scrollTop=scroll;
  });
 }
 protected select(row:BoardHistoryRow):void{
  const target=this.store.select(row,this.projection());if(target)this.selectedTask.emit(target);
 }
}
