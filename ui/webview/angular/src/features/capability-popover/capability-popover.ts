import {ChangeDetectionStrategy,Component,ElementRef,HostListener,Injectable,computed,effect,inject,input,signal,untracked} from '@angular/core';
import {IconButton} from '../../shared/icon/icon';
export const capabilityTabs=[['mcp','MCP'],['subagent','Subagent'],['skill','Skills'],['workflow','Workflow']] as const;
export type CapabilityKind=typeof capabilityTabs[number][0];
export interface CapabilityScope{readonly owner:object;readonly revision:number}
export interface CapabilityRow{readonly kind:CapabilityKind;readonly title:string;readonly description:string;readonly loaded:boolean}
export interface CapabilityProjection extends CapabilityScope{readonly rows:readonly CapabilityRow[]}
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const positive=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>0;
const text=(s:unknown):s is string=>typeof s==='string'&&!!s.trim()&&!/[\p{Cc}\uD800-\uDFFF]/u.test(s)&&new TextEncoder().encode(s).length<=1024;
export function checkedCapabilityRows(scope:CapabilityScope|null,raw:unknown):readonly CapabilityRow[]|undefined{
 if(!scope||!scope.owner||typeof scope.owner!=='object'||!positive(scope.revision)||!record(raw)||!exact(raw,['owner','revision','rows'])||raw.owner!==scope.owner||raw.revision!==scope.revision||!Array.isArray(raw.rows)||raw.rows.length>1152)return;
 const rows:CapabilityRow[]=[];
 for(const row of raw.rows){if(!record(row)||!exact(row,['kind','title','description','loaded'])||!capabilityTabs.some(([kind])=>kind===row.kind)||!text(row.title)||!text(row.description)||typeof row.loaded!=='boolean')return;
  rows.push({kind:row.kind as CapabilityKind,title:row.title,description:row.description,loaded:row.loaded});}
 return rows;
}
@Injectable()
export class CapabilityPopoverStore{
 private readonly active=signal<CapabilityScope|null>(null);
 private readonly rows=signal<readonly CapabilityRow[]|undefined>(undefined);
 private readonly openState=signal(false);
 private readonly tab=signal(0);
 private readonly seen=new WeakMap<object,number>();
 private readonly revoked=new WeakMap<object,number>();
 private readonly retired=new WeakSet<object>();
 readonly open=this.openState.asReadonly();readonly selected=this.tab.asReadonly();readonly available=computed(()=>this.rows()!==undefined);
 readonly entries=computed(()=>this.rows()?.filter(row=>row.kind===capabilityTabs[this.tab()]![0])??[]);
 readonly height=computed(()=>Math.min(180,Math.max(60,...capabilityTabs.map(([kind])=>(this.rows()?.filter(row=>row.kind===kind).length??0)*60))));
 update(scope:CapabilityScope|null,projection:unknown):void{
  const prev=this.active(),prior=this.rows();
  if(prev&&prev.owner!==scope?.owner){this.retired.add(prev.owner);this.close();this.tab.set(0);}
  if(!scope||!scope.owner||typeof scope.owner!=='object'||!positive(scope.revision)||this.retired.has(scope.owner)||(this.seen.get(scope.owner)??0)>scope.revision){this.active.set(null);this.rows.set(undefined);this.close();return;}
  this.seen.set(scope.owner,scope.revision);this.active.set({...scope});
  let checked=(this.revoked.get(scope.owner)??0)>=scope.revision?undefined:checkedCapabilityRows(scope,projection);
  if(prev?.owner===scope.owner&&prev.revision===scope.revision&&prior!==undefined&&checked!==undefined&&JSON.stringify(prior)!==JSON.stringify(checked))checked=undefined;
  if(prev?.owner===scope.owner&&prior!==undefined&&checked===undefined){this.revoked.set(scope.owner,scope.revision);this.close();}
  this.rows.set(checked);
 }
 toggle(){this.openState.update(v=>!v);}
 close(){this.openState.set(false);}
 select(index:number){if(Number.isInteger(index)&&index>=0&&index<capabilityTabs.length)this.tab.set(index);}
 keyboard(key:string,index:number):number|undefined{if(!['ArrowLeft','ArrowRight','Home','End'].includes(key))return;const next=key==='Home'?0:key==='End'?3:(index+(key==='ArrowRight'?1:3))%4;this.select(next);return next;}
}
let nextPopover=0;
@Component({selector:'lit-capability-popover',standalone:true,imports:[IconButton],providers:[CapabilityPopoverStore],changeDetection:ChangeDetectionStrategy.OnPush,templateUrl:'./capability-popover.html',styleUrl:'./capability-popover.css'})
export class CapabilityPopover{
 readonly scope=input<CapabilityScope|null>(null);readonly projection=input<unknown>();readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 readonly en=computed(()=>this.locale()==='en-US');readonly store=inject(CapabilityPopoverStore);readonly tabs=capabilityTabs;readonly id='capability-popover-'+(++nextPopover);
 private readonly element=inject<ElementRef<HTMLElement>>(ElementRef);
 constructor(){effect(()=>{const scope=this.scope(),projection=this.projection();untracked(()=>this.store.update(scope,projection));});}
 tabKey(event:KeyboardEvent,index:number){if(event.isComposing)return;const next=this.store.keyboard(event.key,index);if(next===undefined)return;event.preventDefault();this.element.nativeElement.querySelector<HTMLElement>('[data-capability-index="'+next+'"]')?.focus({preventScroll:true});}
 @HostListener('document:pointerdown',['$event']) outside(event:PointerEvent){if(this.store.open()&&event.target instanceof Node&&!this.element.nativeElement.contains(event.target))this.store.close();}
 @HostListener('document:keydown',['$event']) escape(event:KeyboardEvent){if(!this.store.open()||event.defaultPrevented||event.isComposing||event.key!=='Escape'||!(event.target instanceof Node)||!this.element.nativeElement.contains(event.target))return;event.preventDefault();event.stopPropagation();this.store.close();this.element.nativeElement.querySelector<HTMLElement>('[data-capability-trigger]')?.focus({preventScroll:true});}
}
