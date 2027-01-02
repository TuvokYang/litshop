import {Directive,ElementRef,effect,inject,input,type OnDestroy} from '@angular/core';
import {isIssuedTree,type SafeTree} from './rich-projection.js';

/** Only the closed projector's sealed tree can create namespace elements.
 * Values are never passed to innerHTML, DOMParser, or trusted-HTML bypass.
 * The directive owns exactly the subtree it creates. */
@Directive({selector:'[litSafeRichTree]',standalone:true})
export class SafeRichTree implements OnDestroy{
 readonly tree=input.required<SafeTree>({alias:'litSafeRichTree'});
 private readonly host=inject<ElementRef<HTMLElement>>(ElementRef).nativeElement;
 private mounted?:Element;
 constructor(){effect(()=>{
  const safe=this.tree();
  this.mounted?.remove();this.mounted=undefined;
  if(!isIssuedTree(safe))return;
  this.mounted=this.materialize(safe);
  this.host.append(this.mounted);
 });}
 private materialize(node:SafeTree):Element{
  const doc=this.host.ownerDocument,out=doc.createElementNS(node.namespace,node.tag);
  for(const [key,value] of node.attributes)out.setAttribute(key,value);
  for(const child of node.children)out.append(typeof child==='string'?doc.createTextNode(child):this.materialize(child));
  return out;
 }
 ngOnDestroy():void{this.mounted?.remove();this.mounted=undefined;}
}
