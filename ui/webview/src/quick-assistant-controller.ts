import {decodeQuickAssistantSnapshot,quickAssistantToken,validQuickAssistantInput,type QuickAssistantHost,type QuickAssistantIntent,type QuickAssistantOperation,type QuickAssistantSnapshot} from './quick-assistant-contract.js';

/** Local view state only. The owner must recheck scope/revision and all
 * operations immediately before handling them; this is not authorization. */
export class QuickAssistantController {
 private current?:QuickAssistantSnapshot;
 private sequence=0;
 private pending?:{intent:QuickAssistantIntent;draft:string};
 private closed=false;
 private draftValue='';
 private readonly binding:string;
 constructor(private readonly host:QuickAssistantHost){
  if(!quickAssistantToken(host.binding))throw Error('Invalid assistant presentation binding');
  this.binding=host.binding;
 }
 get snapshot(){return this.current}
 get draft(){return this.draftValue}
 get waiting(){return this.pending!==undefined}
 get canEdit(){return !this.closed&&!!this.current&&!this.pending&&this.current.phase!=='closing'}
 setDraft(value:string){if(this.canEdit)this.draftValue=value}
 apply(raw:unknown):boolean {
  const next=decodeQuickAssistantSnapshot(raw);
  if(this.closed||!next||next.binding!==this.binding||this.current&&next.revision<=this.current.revision)return false;
  // A new thread never inherits a previous thread's unsubmitted text.
  if(this.current&&next.thread!==this.current.thread){this.draftValue='';this.pending=undefined;}
  else if(this.pending&&next.ack?.request===this.pending.intent.request){
   if(next.ack.accepted&&this.pending.intent.operation==='send'&&this.draftValue===this.pending.draft)this.draftValue='';
   this.pending=undefined;
  }
  this.current=next;
  return true;
 }
 can(operation:QuickAssistantOperation):boolean{
  const s=this.current;
  if(this.closed||!s||this.waiting)return false;
  switch(operation){
   case 'send':return s.canSend&&validQuickAssistantInput(this.draftValue);
   case 'stop':return s.canStop;
   case 'new':return s.canNew;
   case 'reference':return s.canReference;
   case 'attach':return s.canAttach;
  }
 }
 request(operation:QuickAssistantOperation):boolean {
  const s=this.current;
  if(!s||!this.can(operation)||this.sequence===Number.MAX_SAFE_INTEGER)return false;
  const base={version:1 as const,type:'quickAssistant.intent' as const,binding:this.binding,revision:s.revision,thread:s.thread,request:++this.sequence};
  const intent:QuickAssistantIntent=operation==='send'?{...base,operation,text:this.draftValue}:{...base,operation};
  this.pending={intent,draft:this.draftValue};
  // A dispatch error is not evidence of no admission. Retain pending;
  // the host may acknowledge or detach this view, but never auto-retry.
  try{this.host.dispatch(intent);}catch{return false;}
  return true;
 }
 detach(){this.closed=true;this.current=undefined;this.pending=undefined;this.draftValue='';}
}
