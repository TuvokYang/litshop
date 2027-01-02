import {FormsModule} from '@angular/forms';
import {afterRenderEffect,ChangeDetectionStrategy,Component,DestroyRef,effect,ElementRef,inject,input,output,untracked} from '@angular/core';
import {ModalComponent} from '../../shared/modal/index.js';
import {ApiStatisticsStore,type ApiStatisticsProjection} from './api-statistics-store.js';

@Component({
 selector:'lit-api-statistics',standalone:true,imports:[ModalComponent,FormsModule],providers:[ApiStatisticsStore],
 changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./api-statistics-dialog.html',
})
export class ApiStatisticsDialog{
 readonly projection=input.required<ApiStatisticsProjection>();
 readonly open=input(false);
 readonly openChange=output<boolean>();
 readonly refresh=output<void>();
 readonly canRefresh=input(false);
 readonly pane=input<Element|null>(null);
 protected readonly store=inject(ApiStatisticsStore);
 private readonly root=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 private readonly destroy=inject(DestroyRef);
 private observer?:ResizeObserver;
 private observedPane?:Element;
 private observedDialog?:HTMLDialogElement;
 private retiredFocus?:Element;
 private listeningWindow?:Window;
 constructor(){
  effect(()=>{
   const p=this.projection(),open=this.open();
   untracked(()=>{
    const active=this.root.ownerDocument.activeElement;
    if(active&&this.root.contains(active)&&active.classList.contains('aps-hit'))this.retiredFocus=active;
    this.store.update(p);
    if(!open)this.store.resetOptions();
   });
  });
  afterRenderEffect({
   earlyRead:()=>{
    const pane=this.pane(),open=this.open();this.store.graph();this.store.summaryRows();this.store.hasMore();
    const dialog=this.root.querySelector<HTMLDialogElement>('dialog.api-statistics');
    return {pane:open?pane:null,dialog:open?dialog:null,measurement:open&&pane&&dialog?.open?this.measure(pane,dialog):undefined};
   },
   write:read=>{
    const {pane,dialog,measurement}=read();this.installAnchor(pane,dialog);
    if(measurement)this.store.anchor(measurement.pane,measurement.dialog,measurement.viewport);
    const retired=this.retiredFocus;this.retiredFocus=undefined;
    if(retired&&!retired.isConnected)dialog?.querySelector<HTMLButtonElement>('.lit-modal-close')?.focus({preventScroll:true});
   },
  });
  this.destroy.onDestroy(()=>this.releaseAnchor());
 }
 private refreshAnchor=():void=>{
  const pane=this.observedPane,dialog=this.observedDialog;
  if(!pane||!dialog?.isConnected||!dialog.open)return;
  const measurement=this.measure(pane,dialog);
  this.store.anchor(measurement.pane,measurement.dialog,measurement.viewport);
 };
 private measure(pane:Element,dialog:HTMLDialogElement){
  const document=dialog.ownerDocument;
  return {pane:pane.getBoundingClientRect(),dialog:dialog.getBoundingClientRect(),viewport:{width:document.documentElement.clientWidth,height:document.documentElement.clientHeight}};
 }
 private installAnchor(pane:Element|null,dialog:HTMLDialogElement|null):void{
  if(pane===this.observedPane&&dialog===this.observedDialog)return;
  this.releaseAnchor();
  if(!pane||!dialog){this.store.clearAnchor();return;}
  this.observedPane=pane;this.observedDialog=dialog;
  const win=dialog.ownerDocument.defaultView;if(!win)return;
  this.listeningWindow=win;
  if(typeof ResizeObserver!=='undefined'){
   this.observer=new ResizeObserver(this.refreshAnchor);
   for(let element:Element|null=pane;element;element=element.parentElement)this.observer.observe(element);
   this.observer.observe(dialog);
  }
  win.addEventListener('resize',this.refreshAnchor);win.addEventListener('scroll',this.refreshAnchor,true);
 }
 private releaseAnchor():void{
  this.observer?.disconnect();this.observer=undefined;
  this.listeningWindow?.removeEventListener('resize',this.refreshAnchor);this.listeningWindow?.removeEventListener('scroll',this.refreshAnchor,true);
  this.listeningWindow=undefined;this.observedPane=undefined;this.observedDialog=undefined;
 }
 protected requestRefresh():void{if(this.open()&&this.canRefresh())this.refresh.emit();}
}
