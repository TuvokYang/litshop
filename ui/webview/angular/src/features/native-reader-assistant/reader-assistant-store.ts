import {computed,DestroyRef,inject,Injectable,signal} from '@angular/core';
import {decodeReaderAssistantSnapshot,validQuestion} from './reader-assistant-contract';
import type {NativeReaderAssistantPort,ReaderAssistantCommand,ReaderAssistantSnapshot,ReaderCommandKind} from './reader-assistant-contract';
import {projectMessageBlocks} from '../../shared/message-content/message-blocks';
import type {MessageBlock} from '../../shared/message-content/message-blocks';
import {NATIVE_READER_ASSISTANT_PORT,NATIVE_READER_ASSISTANT_UNCHANGED} from './reader-assistant-physical-port';

const labels:Record<ReaderAssistantSnapshot['phase'],string>={
  'missing-model':'请先在设置中配置对应角色的模型','failed':'暂时不可用','review-required':'',
  'context-limited':'上下文不足','archive-limited':'当前对话记录已达容量上限','saving':'保存中','completed':'',
  'stopping':'正在停止','running':'回复中','incomplete':'未完成','loading':'发送中','closed':'','ready':'',
};

@Injectable()
export class ReaderAssistantStore {
  private readonly current=signal<ReaderAssistantSnapshot|null>(null);
  private readonly consumed=signal<string|null>(null);
  readonly snapshot=this.current.asReadonly();
  readonly draft=signal('');
  readonly pending=signal(false);
  readonly unavailable=signal(false);
  readonly status=computed(()=>{
    const s=this.snapshot();
    if(this.unavailable())return '阅读助手连接已关闭';
    if(!s)return '加载中';
    if(s.phase==='missing-model')return s.purpose==='translation'?'请先设置翻译模型':'请先设置助手模型';
    if(s.purpose==='translation'&&s.phase==='running')return '翻译中';
    if(s.purpose==='summary'&&s.phase==='running')return '总结中';
    if(s.commands.retrySave&&s.phase==='failed')return '保存失败';
    return labels[s.phase];
  });
  private readonly offer=computed(()=>{
    const s=this.snapshot();
    if(!s||s.revision===this.consumed()||this.pending())return null;
    return s.commands;
  });
  readonly canSend=computed(()=>!!this.offer()?.send&&validQuestion(this.draft()));
  readonly canStop=computed(()=>!!this.offer()?.stop);
  readonly canSummarize=computed(()=>!!this.offer()?.summarize);
  readonly canRetrySave=computed(()=>!!this.offer()?.retrySave);
  readonly canSettings=computed(()=>!!this.offer()?.settings);
  readonly canReview=computed(()=>this.offer()?.review??null);
  // Existing guarded MessageBody, not API completion cards. Memoize
  // committed messages so a streaming answer does not reparse history.
  private readonly messageCache=new Map<number,{role:'user'|'assistant';text:string;blocks:readonly MessageBlock[]}>();
  readonly renderedMessages=computed(()=>{
    const messages=this.snapshot()?.messages??[];
    for(const index of this.messageCache.keys())if(index>=messages.length)this.messageCache.delete(index);
    return messages.map((message,index)=>{
      const old=this.messageCache.get(index);
      const projected=old&&old.role===message.role&&old.text===message.text?old:{
        role:message.role,text:message.text,blocks:projectMessageBlocks(message.text,message.role==='assistant'),
      };
      this.messageCache.set(index,projected);return projected;
    });
  });
  private lastAnswer:{text:string;blocks:readonly MessageBlock[]}|null=null;
  readonly renderedAnswer=computed(()=>{
    const s=this.snapshot(),text=s?.purpose==='translation'?null:s?.answer;
    if(!text){this.lastAnswer=null;return [];}
    if(this.lastAnswer?.text===text)return this.lastAnswer.blocks;
    const blocks=projectMessageBlocks(text,true);this.lastAnswer={text,blocks};return blocks;
  });
  readonly contextPercent=computed(()=>{
    const c=this.snapshot()?.context;
    if(!c)return null;
    const divisor=BigInt(c.size);const n=BigInt(c.used)*100n/divisor;
    return Number(n>100n?100n:n);
  });
  private port:NativeReaderAssistantPort|null=null;
  private lifetime:AbortController|null=null;
  private reading=false;
  private readSerial=0;
  private seen=-1n;
  private readonly usedEvents=new WeakSet<Event>();
  constructor(){
    const physical=inject(NATIVE_READER_ASSISTANT_PORT,{optional:true});
    let timer:ReturnType<typeof setTimeout>|undefined;let destroyed=false;
    inject(DestroyRef).onDestroy(()=>{destroyed=true;if(timer!==undefined)clearTimeout(timer);this.detach();});
    if(physical){
      this.attach(physical);
      const poll=async()=>{
        if(destroyed||this.unavailable())return;
        if(!this.pending())await this.refresh();
        if(!destroyed&&!this.unavailable())timer=setTimeout(()=>void poll(),300);
      };
      void poll();
    }
  }
  attach(port:NativeReaderAssistantPort):void{
    this.detach();this.port=port;this.lifetime=new AbortController();this.seen=-1n;this.unavailable.set(false);
  }
  detach():void{
    this.lifetime?.abort();this.lifetime=null;this.port=null;this.reading=false;this.readSerial++;
    this.current.set(null);this.messageCache.clear();this.lastAnswer=null;this.consumed.set(null);this.draft.set('');this.pending.set(false);this.unavailable.set(true);
  }
  /** Owner drives refresh. No global browser polling or endpoint guessing. */
  async refresh():Promise<boolean>{
    const p=this.port,l=this.lifetime;
    if(!p||!l||this.reading)return false;
    this.reading=true;const serial=++this.readSerial;
    try{
      const raw=await p.read(l.signal);
      if(this.lifetime!==l||l.signal.aborted||serial!==this.readSerial)return false;
      if(raw===NATIVE_READER_ASSISTANT_UNCHANGED){
        // Keep the previous immutable snapshot, DOM identity, selection and
        // scroll state; do not clone a long transcript every idle tick.
        if(!this.current()){this.detach();return false;}
        return true;
      }
      const snap=decodeReaderAssistantSnapshot(raw,p.scope);
      if(!snap){this.detach();return false;}
      if(BigInt(snap.revision)<this.seen)return false;
      this.seen=BigInt(snap.revision);this.current.set(snap);this.unavailable.set(false);return true;
    }catch{
      if(this.lifetime===l&&serial===this.readSerial){this.current.set(null);this.unavailable.set(true);}return false;
    }finally{if(this.lifetime===l&&serial===this.readSerial)this.reading=false;}
  }
  async send(event:Event,shownRevision?:string):Promise<boolean>{return this.dispatch(event,'send',shownRevision);}
  async stop(event:Event,shownRevision?:string):Promise<boolean>{return this.dispatch(event,'stop',shownRevision);}
  async summarize(event:Event,shownRevision:string):Promise<boolean>{return this.dispatch(event,'summarize',shownRevision);}
  async retrySave(event:Event,shownRevision:string):Promise<boolean>{return this.dispatch(event,'retry-save',shownRevision);}
  async settings(event:Event,shownRevision:string):Promise<boolean>{return this.dispatch(event,'open-settings',shownRevision);}
  async decideReview(event:Event,shownRevision:string,kind:'launch'|'prompt',approved:boolean):Promise<boolean>{
    if(kind!==this.canReview())return false;
    const command:ReaderCommandKind=kind==='launch'?(approved?'allow-launch':'deny-launch'):(approved?'allow-prompt':'deny-prompt');
    return this.dispatch(event,command,shownRevision);
  }
  private allows(kind:ReaderCommandKind):boolean{
    switch(kind){
      case 'send':return this.canSend();case 'stop':return this.canStop();
      case 'summarize':return this.canSummarize();case 'retry-save':return this.canRetrySave();case 'open-settings':return this.canSettings();
      case 'allow-launch':case 'deny-launch':return this.canReview()==='launch';
      case 'allow-prompt':case 'deny-prompt':return this.canReview()==='prompt';
    }
  }
  private async dispatch(event:Event,kind:ReaderCommandKind,shownRevision?:string):Promise<boolean>{
    const p=this.port,l=this.lifetime,s=this.snapshot(),draft=this.draft();
    if(!p||!l||!s||!event.isTrusted||this.usedEvents.has(event)||
      (shownRevision!==undefined&&shownRevision!==s.revision)||!this.allows(kind))return false;
    this.usedEvents.add(event);this.pending.set(true);this.consumed.set(s.revision);
    // In-flight reads issued before this command cannot republish an old
    // offer or replace its successor. Native gate is the second fence.
    this.readSerial++;this.reading=false;
    const wire:ReaderAssistantCommand={version:1,scope:s.scope,revision:s.revision,
      command:kind==='send'?{kind:'send',question:draft.trim()}:{kind}};
    try{
      await p.command(wire,l.signal);
      if(this.lifetime!==l||l.signal.aborted)return false;
      // Admission/response still comes only from subsequent real projection.
      if(kind==='send'&&this.draft()===draft)this.draft.set('');
      // Never reuse the consumed command offer, even if host read fails.
      this.current.set(null);
      await this.refresh();return true;
    }catch{
      if(this.lifetime===l){this.current.set(null);await this.refresh();}
      return false;
    }finally{if(this.lifetime===l)this.pending.set(false);}
  }
}
