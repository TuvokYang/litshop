import { Injectable, InjectionToken, computed, inject, signal } from '@angular/core';
import {
  decodeHostMessage, formatBalance, formatTokens,
  type ChoiceGroup, type Command, type CommandEnvelope, type Operation,
  type PermissionMode, type QueueWhen, type ResearchSnapshot, type WorkspaceFileRef,
} from '../../../../src/contracts.js';

export interface ResearchComposerHost { send(intent: CommandEnvelope): void|boolean }
export const RESEARCH_COMPOSER_HOST = new InjectionToken<ResearchComposerHost>('Litshop Research composer owner');
export type ComposerPanel = 'policy'|'agent'|'model'|'thinking'|'context'|'queue'|'usage'|'capabilities';
type ChoiceField = 'agent'|'model'|'thinking';
export interface ComposerScope { readonly epoch:number; readonly projectId:string; readonly taskId:string; readonly generation:string|null; readonly revision:number }
interface Draft { text:string; pending?:{ requestId:string; text:string; envelope:CommandEnvelope }; feedback?:string }
const panelNames = ['MCP','Subagent','Skills','Workflow'] as const;
const modeLabels:Record<PermissionMode,[string,string]> = {manual:['手动','Manual'],scoped_auto:['自动授权','Auto authorize'],reviewer:['审查','Review']};
const operationLabels:Record<Operation,[string,string]> = {read:['读取','Read'],edit:['编辑','Edit'],delete:['删除','Delete'],execute:['运行','Run'],external:['外部连接','External connection'],network:['联网','Network']};
const choiceFields:readonly ChoiceField[]=['agent','model','thinking'];
const emptyDraft:Draft={text:''};
const live=(s:ResearchSnapshot)=>!s.progress||s.progress.transcriptAvailable;
const generation=(s:ResearchSnapshot)=>s.progress?.projectGeneration??null;
const keyOf=(s:ResearchSnapshot)=>JSON.stringify([s.projectId,s.taskId,generation(s)]);
const textOkay=(text:string)=>text.length<=65536&&!text.includes('\0')&&!!text.trim();
const fileEqual=(a:WorkspaceFileRef,b:WorkspaceFileRef)=>a.workspaceId===b.workspaceId&&a.generation===b.generation&&a.relativePath===b.relativePath&&a.sha256===b.sha256;
function choiceGroup(s:ResearchSnapshot,field:ChoiceField):ChoiceGroup|undefined{
  return field==='agent'?s.agents:field==='model'?s.models:s.thinking;
}
/** Owner-side admission is still authoritative. This guard prevents stale/hidden
 * presentation controls from proposing a command that the live host didn't expose. */
export function canComposeCommand(s:ResearchSnapshot,c:Command):boolean{
  if(!live(s))return false;
  switch(c.kind){
    case 'submit': return textOkay(c.text)&&(c.when!==undefined?s.queueModes.includes(c.when):s.canSend);
    case 'stop': return s.canStop;
    case 'pick_attachment':return s.canAttach;
    case 'voice_input':return s.canVoice===true;
    case 'add_context':return !!s.contextChoices?.some(x=>x.id===c.id);
    case 'remove_context':return !!s.contexts?.some(x=>x.id===c.id);
    case 'remove_attachment':return s.attachments.some(f=>fileEqual(f,c.file));
    case 'remove_queue':return s.queue.some(e=>e.id===c.entryId);
    case 'choose':{const group=choiceGroup(s,c.field);return !!group&&group.selectable!==false&&group.choices.some(x=>x.id===c.id);}
    case 'set_mode':return !!s.policy?.allowedModes.includes(c.mode);
    case 'set_policy':return !!s.policy?.rows.some(row=>row.operation===c.operation&&row.editable);
    case 'answer_permission':return s.pendingPermission?.id===c.requestId&&s.pendingPermission.options.some(o=>o.id===c.optionId);
    default:return false;
  }
}
const describeQueue=(when:QueueWhen,en:boolean)=>when==='next_turn'?(en?'Next turn':'下一轮发送'):(en?'After completion':'完成后发送');
function choiceView(s:ResearchSnapshot,field:ChoiceField,enabled:boolean,en:boolean){
  const group=enabled?choiceGroup(s,field):undefined;
  const label=field==='agent'?'Agent':field==='model'?(en?'Model':'模型'):(en?'Thinking':'思考');
  return {field,label,icon:field==='agent'?'agent':field==='model'?'document':'research',
    text:group?.choices.find(x=>x.id===group.currentId)?.label??label+' —',
    choices:group?.choices??[],enabled:!!group?.choices.length&&group.selectable!==false,
    detail:field==='model'?(en?'Context window: ':'上下文窗口：')+(s.stats?.context?formatTokens(s.stats.context.size):'—'):undefined};
}
function deriveUsage(s:ResearchSnapshot,enabled:boolean,en:boolean){
  const stat=enabled?s.stats:undefined,context=stat?.context,observed=!stat?s.progress?.execution:undefined;
  const rounds=stat?.rounds??observed?.linkedPhysicalTurns,tools=stat?.toolCalls??observed?.distinctObservedToolCalls;
  const speed=stat?.currentTps;
  const summary=(en?'Turns ':'轮次 ')+(rounds??'—')+' · '+(en?'Tools ':'工具 ')+(tools??'—')+' · '+(en?'Speed ':'速度 ')+(speed===undefined?'—':speed.toFixed(2))+' TPS';
  const ratio=context&&context.size>0?Math.max(0,Math.min(100,context.used/context.size*100)):null;
  return {summary,detail:observed?(en?'Archived observed counts, not live totals':'归档观测统计，非实时总量'):(en?'Live statistics; — means unreported':'实时统计；— 表示未报告'),
    quota:stat?.quotaRemainingPercent!==undefined&&stat.quotaRemainingPercent<=100?Math.round(stat.quotaRemainingPercent)+'%':'—%',
    balance:stat?.balance?formatBalance(stat.balance.amount,stat.balance.currency)??'—':'—',
    ratio, contextTotal:context?formatTokens(context.used)+' / '+formatTokens(context.size):'— / —',
    contextRows:[{label:en?'Tools':'工具',value:context?.tools},{label:en?'Conversation':'对话',value:context?.conversation},
      {label:en?'System prompt':'系统提示词',value:context?.systemPrompt},{label:'MCP',value:context?.mcp}].map(r=>({label:r.label,text:r.value===undefined?'—':formatTokens(r.value)}))};
}
function labels(en:boolean){return en?{permission:'Project permissions',inside:'Workspace',outside:'Outside workspace',attach:'Add attachment',context:'Add context',remove:'Remove',send:'Send',stop:'Pause',queue:'Queue',voice:'Voice input',voiceStop:'Stop recording',recording:'Recording',capabilities:'Capabilities',unavailable:'Capability list unavailable for this session.',usage:'Context and statistics',readOnly:'Read only',placeholder:'Enter a message',hint:'Ctrl+Enter to send',pending:'Awaiting delivery confirmation',unknown:'Delivery uncertain',noModel:'',balance:'Balance',quota:'Quota'}:
 {permission:'项目权限',inside:'工作区',outside:'工作区外',attach:'添加附件',context:'添加上下文',remove:'移除',send:'发送',stop:'暂停',queue:'排队',voice:'语音输入',voiceStop:'停止录音',recording:'录音中',capabilities:'能力',unavailable:'当前会话能力列表暂不可用',usage:'上下文和统计',readOnly:'只读',placeholder:'输入消息',hint:'Ctrl+Enter 发送',pending:'等待发送结果',unknown:'发送结果未确认',noModel:'',balance:'余额',quota:'额度'};}
@Injectable()
export class ResearchComposerStore {
  private readonly host=inject(RESEARCH_COMPOSER_HOST,{optional:true});
  private readonly snapshot=signal<ResearchSnapshot|null>(null);
  private readonly scope=signal<ComposerScope|null>(null);
  private readonly drafts=signal<ReadonlyMap<string,Draft>>(new Map());
  private readonly panelState=signal<ComposerPanel|null>(null);
  private readonly capabilityState=signal<number>(0);
  private composing=false;private epoch=0;private sequence=0;
  private readonly tokenPrefix=globalThis.crypto?.randomUUID?.()??'local-'+Date.now().toString(36);
  readonly view=computed(()=>{
    const s=this.snapshot(),scope=this.scope();if(!s||!scope)return null;
    const en=s.locale==='en-US',t=labels(en),enabled=live(s)&&!!this.host;
    const draft=this.drafts().get(keyOf(s))??emptyDraft;
    const canSubmit=enabled&&!draft.pending&&s.canSend&&textOkay(draft.text);
    const canQueue=enabled&&!draft.pending&&s.queueModes.length>0&&textOkay(draft.text);
    const stopping=enabled&&s.canStop;
    const p=enabled?s.policy:undefined;
    return {scope,t,en,enabled,draft:draft.text,feedback:draft.feedback??(draft.pending?t.pending:''),
      panel:this.panelState(),capabilityIndex:this.capabilityState(),capabilityTabs:panelNames,
      attachments:s.attachments,contexts:s.contexts??[],contextChoices:enabled?s.contextChoices??[]:[],
      canContext:enabled&&!!s.contextChoices?.length,canAttach:enabled&&s.canAttach,canVoice:enabled&&s.canVoice===true,recording:enabled&&s.canVoice===true&&s.voiceActive===true,
      sendEnabled:stopping||canSubmit,sendIcon:stopping?'stop':'send',sendLabel:stopping?t.stop:t.send,canSubmit,canQueue,
      queueModes:enabled?s.queueModes.map(when=>({when,label:describeQueue(when,en)})):[],
      queue:s.queue.map(q=>({...q,label:describeQueue(q.when,en)})),
      choices:choiceFields.map(field=>choiceView(s,field,enabled,en)),
      policy:p?{mode:p.mode,label:modeLabels[p.mode][en?1:0],modes:p.allowedModes.map(mode=>({mode,label:modeLabels[mode][en?1:0]})),rows:p.rows.map(row=>({...row,label:operationLabels[row.operation][en?1:0]}))}:undefined,
      pendingPermission:enabled?s.pendingPermission:undefined,
      usage:deriveUsage(s,enabled,en),hint:!enabled?t.readOnly:s.canSend?t.hint:'',inputDisabled:!enabled,
    };
  });
  private writeDraft(key:string,draft:Draft){this.drafts.update(old=>{const next=new Map(old);next.set(key,draft);while(next.size>128){const first=next.keys().next().value as string|undefined;if(first===undefined||first===key)break;next.delete(first);}return next;});}
  private exact(expected:ComposerScope):ResearchSnapshot|null {
    const current=this.scope(),s=this.snapshot();
    return current&&s&&expected.epoch===current.epoch&&expected.projectId===current.projectId&&expected.taskId===current.taskId&&expected.generation===current.generation&&expected.revision===current.revision?s:null;
  }
  /** Local textarea events belong to the mounted session epoch, not a
   * particular polling revision. Angular can still deliver buffered IME
   * output before its template has rendered the next authoritative view.
   * This does not authorize or rebase any host command. */
  private localInput(expected:ComposerScope):ResearchSnapshot|null {
    const current=this.scope(),s=this.snapshot();
    return current&&s&&expected.epoch===current.epoch&&expected.projectId===current.projectId&&expected.taskId===current.taskId&&expected.generation===current.generation&&expected.revision<=current.revision?s:null;
  }
  /** Called by owner upon receiving the exact authoritative snapshot. */
  receive(raw:unknown):boolean {
    const message=decodeHostMessage(raw);if(!message)return false;
    if(message.type==='research.clear'){this.clear();return true;}
    const s=message.snapshot,prior=this.snapshot(),prev=this.scope();
    if(prior&&prior.projectId===s.projectId&&prior.taskId===s.taskId&&generation(prior)!==null&&generation(s)===null)return false;
    if(prior&&prior.projectId===s.projectId){
      const old=generation(prior),next=generation(s);
      if(old!==null&&next!==null&&/^[0-9]+$/.test(old)&&/^[0-9]+$/.test(next)&&BigInt(next)<BigInt(old))return false;
    }
    const same=prior!==null&&keyOf(prior)===keyOf(s);
    if(same&&prev&&s.revision<=prev.revision)return false;
    if(!same){this.epoch++;this.panelState.set(null);this.composing=false;}
    this.scope.set({epoch:this.epoch,projectId:s.projectId,taskId:s.taskId,generation:generation(s),revision:s.revision});
    const key=keyOf(s),draft=this.drafts().get(key);
    if(draft?.pending&&s.submissionResult?.requestId===draft.pending.requestId){
      this.writeDraft(key,{text:s.submissionResult.accepted&&draft.text===draft.pending.text?'':draft.text});
    }
    this.snapshot.set(s);
    if(!live(s)){this.panelState.set(null);this.composing=false;}
    return true;
  }
  setSnapshot(snapshot:ResearchSnapshot|null):boolean{return snapshot===null?(this.clear(),true):this.receive({version:1,type:'research.snapshot',snapshot});}
  clear():void{this.epoch++;this.scope.set(null);this.snapshot.set(null);this.panelState.set(null);this.drafts.set(new Map());this.composing=false;}
  edit(expected:ComposerScope,text:string):void{
    const s=this.localInput(expected);if(!s||!this.host||!live(s))return;
    const key=keyOf(s),d=this.drafts().get(key)??emptyDraft;
    this.writeDraft(key,{...d,text});
    if(!this.composing&&text.endsWith('@')&&s.contextChoices?.length)this.panelState.set('context');
  }
  composition(expected:ComposerScope,active:boolean){const s=this.localInput(expected);if(s&&this.host&&live(s))this.composing=active;}
  toggle(expected:ComposerScope,panel:ComposerPanel):void{
    const s=this.exact(expected);if(!s)return;const v=this.view();if(!v)return;
    const valid=panel==='capabilities'||panel==='usage'||(panel==='policy'&&!!v.policy)||(panel==='context'&&v.canContext)||(panel==='queue'&&v.canQueue)||
      v.choices.some(c=>c.field===panel&&c.enabled);
    if(valid)this.panelState.set(this.panelState()===panel?null:panel);
  }
  closePanel():void{this.panelState.set(null);}
  selectCapability(index:number){if(Number.isInteger(index)&&index>=0&&index<panelNames.length)this.capabilityState.set(index);}
  capabilityKey(event:KeyboardEvent):number|null{
    const current=this.capabilityState(),last=panelNames.length-1;
    const next=event.key==='Home'?0:event.key==='End'?last:event.key==='ArrowLeft'?(current+last)%(last+1):event.key==='ArrowRight'?(current+1)%(last+1):null;
    if(next!==null){event.preventDefault();this.selectCapability(next);}return next;
  }
  dispatch(expected:ComposerScope,command:Command):boolean{
    const s=this.exact(expected),host=this.host;if(!s||!host||!canComposeCommand(s,command))return false;
    const key=keyOf(s),draft=this.drafts().get(key)??emptyDraft;
    if(command.kind==='submit'&&(this.composing||draft.pending||draft.text!==command.text))return false;
    const envelope:CommandEnvelope={version:1,type:'research.intent',projectId:s.projectId,taskId:s.taskId,expectedRevision:s.revision,requestId:'composer-'+this.tokenPrefix+'-'+(++this.sequence),command};
    if(command.kind==='submit')this.writeDraft(key,{...draft,pending:{requestId:envelope.requestId,text:command.text,envelope},feedback:undefined});
    this.closePanel();
    try{if(host.send(envelope)===false){if(command.kind==='submit')this.rejectUnsent(envelope);return false;}return true;}catch{
      // Unknown transport result must not silently retry or clear the draft.
      if(command.kind==='submit'){const d=this.drafts().get(key);if(d?.pending?.requestId===envelope.requestId)this.writeDraft(key,{...d,feedback:labels(s.locale==='en-US').unknown});}
      return false;
    }
  }
  rejectUnsent(intent:CommandEnvelope):boolean {
    const s=this.snapshot();if(!s||intent.command.kind!=='submit'||intent.projectId!==s.projectId||intent.taskId!==s.taskId)return false;
    const key=keyOf(s),d=this.drafts().get(key);if(!d?.pending||d.pending.envelope.requestId!==intent.requestId||d.pending.envelope.expectedRevision!==intent.expectedRevision||d.pending.text!==intent.command.text)return false;
    this.writeDraft(key,{text:d.text});return true;
  }
  togglePolicy(expected:ComposerScope,operation:Operation,scope:'inside'|'outside',event:Event):void{
    // Do not optimistically check a permission box. The owner returns the
    // exact updated policy after its own authorization procedure.
    event.preventDefault();
    const s=this.exact(expected);const row=s?.policy?.rows.find(r=>r.operation===operation);
    if(row?.editable)this.dispatch(expected,{kind:'set_policy',operation,scope,enabled:!row[scope]});
  }
  submit(expected:ComposerScope,when?:QueueWhen):boolean{
    const s=this.exact(expected);if(!s)return false;const text=(this.drafts().get(keyOf(s))??emptyDraft).text;
    return this.dispatch(expected,{kind:'submit',text,...(when!==undefined?{when}:{})});
  }
  sendOrStop(expected:ComposerScope):boolean{const s=this.exact(expected);return !!s&&(s.canStop?this.dispatch(expected,{kind:'stop'}):this.submit(expected));}
  shortcut(expected:ComposerScope,event:KeyboardEvent):void {
    if(event.key==='Enter'&&(event.ctrlKey||event.metaKey)&&!event.isComposing&&event.keyCode!==229&&!this.composing&&this.submit(expected))event.preventDefault();
  }
}
