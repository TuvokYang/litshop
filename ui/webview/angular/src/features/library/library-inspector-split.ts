import { DecimalPipe, NgTemplateOutlet } from '@angular/common';
import { ChangeDetectionStrategy, Component, computed, ElementRef, inject, input, signal } from '@angular/core';
import type {NativeLiteratureInspector,SavedReaderRecord} from '../native-reader/native-inspector-contract';

type Tab='summary'|'dialogue'|'notes';
@Component({
 selector:'lit-library-inspector-split',standalone:true,imports:[DecimalPipe,NgTemplateOutlet],changeDetection:ChangeDetectionStrategy.OnPush,
 templateUrl:'./library-inspector-split.html',styleUrl:'./library-inspector-split.css',
 host:{'[class.native-split]':'data() !== null'},
})
export class LibraryInspectorSplit {
 readonly data=input<NativeLiteratureInspector|null>(null);
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 protected readonly zh=computed(()=>this.locale()==='zh-CN');
 protected readonly top=signal(true);
 protected readonly bottom=signal(true);
 protected readonly tab=signal<Tab>('summary');
 protected readonly ratio=signal(.48);
 private readonly element=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 private drag?:{id:number;start:number;ratio:number;height:number;data:NativeLiteratureInspector};
 protected readonly tracks=computed(()=>{
  if(this.top()&&this.bottom())return `minmax(0,${this.ratio()}fr) 8px minmax(0,${1-this.ratio()}fr)`;
  return this.top()?'minmax(0,1fr) auto':this.bottom()?'auto minmax(0,1fr)':'auto auto';
 });
 protected toggleTop(){this.drag=undefined;this.top.update(v=>!v);}
 protected toggleBottom(){this.drag=undefined;this.bottom.update(v=>!v);}
 protected select(tab:Tab){this.tab.set(tab);this.bottom.set(true);}
 protected changeRatio(n:number){if(Number.isFinite(n))this.ratio.set(Math.max(.22,Math.min(.78,n)));}
 protected press(event:PointerEvent){
  const data=this.data(),height=this.element.clientHeight;
  if(!data||!this.top()||!this.bottom()||event.button!==0||height<24)return;
  this.drag={id:event.pointerId,start:event.clientY,ratio:this.ratio(),height:height-8,data};
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);event.preventDefault();
 }
 protected move(event:PointerEvent){
  const p=this.drag;
  if(!p||p.id!==event.pointerId||p.data!==this.data()||!this.top()||!this.bottom())return;
  this.changeRatio(p.ratio+(event.clientY-p.start)/p.height);
 }
 protected release(event:PointerEvent){if(this.drag?.id===event.pointerId)this.drag=undefined;}
 protected keyboard(event:KeyboardEvent){
  if(event.key==='ArrowUp'||event.key==='ArrowDown'||event.key==='Home'||event.key==='End'){
   this.changeRatio(event.key==='Home' ? .22 : event.key==='End' ? .78 : this.ratio()+(event.key==='ArrowUp'?-.04:.04));event.preventDefault();
  }
 }
 protected records(data:NativeLiteratureInspector):readonly SavedReaderRecord[]{return this.tab()==='summary'?data.summary.rows:data.dialogue.rows;}
 protected sectionPartial(data:NativeLiteratureInspector){return data[this.tab()].partial;}
 protected messageTime(ms:string){const n=Number(ms);return Number.isSafeInteger(n)&&n>0&&n<=8640000000000000?new Date(n).toLocaleString(this.locale()):'';}
}
