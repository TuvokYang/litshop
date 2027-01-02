import { DOCUMENT } from '@angular/common';
import { afterEveryRender, DestroyRef, Directive, ElementRef, inject } from '@angular/core';

/**
 * UI geometry only. Existing profile scroll-snap plus paint suppression of
 * clipped collapsed headings. Native details and expanded content still scroll.
 */
@Directive({selector:'[litSettingsWholeRows]',standalone:true})
export class SettingsWholeRows {
 private readonly list=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 private readonly document=inject(DOCUMENT);
 private readonly destroy=inject(DestroyRef);
 private observed:HTMLElement[]=[];
 private observer?:ResizeObserver;
 constructor(){
  const update=()=>this.update();
  this.list.addEventListener('scroll',update,{passive:true});
  this.list.addEventListener('toggle',update,true);
  this.list.addEventListener('focusout',update);
  const focus=(event:FocusEvent)=>{
   const row=(event.target as HTMLElement|null)?.closest<HTMLElement>('.agent-profile-row,.agent-settings-add');
   if(row&&!row.hasAttribute('open')&&row.hasAttribute('data-clipped'))row.scrollIntoView?.({block:'nearest'});
   this.update();
  };
  this.list.addEventListener('focusin',focus);
  if(typeof ResizeObserver!=='undefined'){this.observer=new ResizeObserver(update);this.observer.observe(this.list);}
  afterEveryRender(()=>{
   const rows=Array.from(this.list.querySelectorAll<HTMLElement>('.agent-profile-row,.agent-settings-add'));
   for(const row of this.observed)if(!rows.includes(row))this.observer?.unobserve(row);
   for(const row of rows)if(!this.observed.includes(row))this.observer?.observe(row);
   this.observed=rows;this.update();
  });
  this.destroy.onDestroy(()=>{this.observer?.disconnect();this.list.removeEventListener('scroll',update);this.list.removeEventListener('toggle',update,true);this.list.removeEventListener('focusout',update);this.list.removeEventListener('focusin',focus);});
 }
 private update():void {
  const list=this.list,rows=this.observed;
  const visible=rows.filter(row=>!row.hidden&&row.getBoundingClientRect().height>0);
  const end=visible.at(-1);let tail=0;
  if(end===list.lastElementChild&&end?.classList.contains('agent-settings-add')&&visible.every(row=>!row.hasAttribute('open'))){
   const last=end.getBoundingClientRect().bottom,first=visible[0]!.getBoundingClientRect().top,capacity=list.clientHeight;
   if(last-first>capacity+.5){let i=visible.length-1;while(i>0&&last-visible[i-1]!.getBoundingClientRect().top<=capacity+.1)i--;tail=Math.max(0,capacity-(last-visible[i]!.getBoundingClientRect().top));}
  }
  const padding=tail.toFixed(2)+'px';if(list.style.getPropertyValue('--agent-list-tail')!==padding)list.style.setProperty('--agent-list-tail',padding);
  const bounds=list.getBoundingClientRect(),top=bounds.top+list.clientTop,bottom=top+list.clientHeight;
  for(const row of rows){const r=row.getBoundingClientRect();row.toggleAttribute('data-clipped',!row.hidden&&!row.hasAttribute('open')&&!row.contains(this.document.activeElement)
   &&r.height>0&&r.height<=list.clientHeight+1&&(r.top<top-.5||r.bottom>bottom+.5));}
 }
}
