import {DestroyRef,Injectable,Injector,inject} from '@angular/core';
import type {HandoffEvidencePort,HandoffEvidenceIntent} from '../handoff-evidence';
import {HandoffEvidenceStore} from '../handoff-evidence';
import {BrowserWorkbenchStore} from './browser-workbench-store';

/** Translate the existing UI intent into the existing read-only daemon RPC.
 * No provider/command, cross-scope lookup or synthetic records. Owner store
 * and HandoffEvidenceStore both verify the receipt and current epoch. */
@Injectable()
export class BrowserHandoffPort implements HandoffEvidencePort{
 private readonly owner=inject(BrowserWorkbenchStore);
 private readonly injector=inject(Injector);
 private closed=false;
 constructor(){inject(DestroyRef).onDestroy(()=>this.closed=true);}
 send(intent:HandoffEvidenceIntent):boolean{
  if(this.closed)return false;
  if(intent.type==='research.handoff.navigate'){
   this.owner.navigateHandoff(intent.query);return true;
  }
  const receive=(raw:unknown)=>{if(!this.closed)this.injector.get(HandoffEvidenceStore).receive(raw);};
  if(intent.type==='research.handoff-detail.request'){
   void this.owner.detailHandoff(intent.query).then(detail=>receive({version:1,type:'research.handoff-detail.response',requestId:intent.requestId,...(detail?{detail}:{})}));
   return true;
  }
  if(intent.type==='research.evidence.request'){
   void this.owner.researchEvidence(intent.query).then(page=>receive({version:1,type:'research.evidence.response',requestId:intent.requestId,...(page?{page}:{})}));
   return true;
  }
  return false;
 }
}
