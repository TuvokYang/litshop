import {computed,Injectable,signal,type OnDestroy} from '@angular/core';
import type {ResearchSnapshot} from '../../../../src/contracts.js';
import {decodeOwnerDiff,type Offer,type View} from './artifact-diff-model.js';
export type Current=()=>{snapshot:ResearchSnapshot;offer:Offer}|undefined;
@Injectable() export class ArtifactDiffStore implements OnDestroy{
 private serial=0;private retired=false;private readonly value=signal<View|undefined>(undefined);
 readonly available=computed(()=>!!this.value());readonly view=this.value.asReadonly();private snapshot?:ResearchSnapshot;private offer?:Offer;
 retain(current:Current):void{const held=current();if(!held||held.snapshot!==this.snapshot||held.offer!==this.offer)this.clear();}
 clear():void{this.serial++;this.snapshot=undefined;this.offer=undefined;this.value.set(undefined);}
 async apply(raw:unknown,current:Current):Promise<boolean>{this.clear();const held=current();if(this.retired||!held)return false;const generation=this.serial;let offer:Offer,snapshot:ResearchSnapshot;try{offer=structuredClone(held.offer);snapshot=structuredClone(held.snapshot);}catch{return false;}this.snapshot=held.snapshot;this.offer=held.offer;const view=await decodeOwnerDiff(snapshot,offer,raw),now=current();if(!view||this.retired||generation!==this.serial||!now||now.snapshot!==held.snapshot||now.offer!==held.offer)return false;this.value.set(view);return true;}
 ngOnDestroy():void{this.retired=true;this.clear();}
}
