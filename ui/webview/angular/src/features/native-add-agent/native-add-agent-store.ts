import {computed,Injectable,signal,type OnDestroy} from '@angular/core';
import {addAgentScope,decodeNativeAddAgentSnapshot,matchNativeAddAgentIntent,validAddAgentName,type BuiltinPreset,type NativeAddAgentCommand,type NativeAddAgentPort,type NativeAddAgentSnapshot} from './native-add-agent-contract';

type Action='browse_file'|'browse_folder'|'native_details'|'cancel'|'apply';
const names={codex:'Codex',antigravity:'Google Antigravity',gemini:'Gemini CLI',opencode:'OpenCode',custom:'手动指定程序'} as const;
const status={manual:'手动配置',scanning:'检测中…',found:'本机已发现',missing:'未发现，需要安装',unsupported:'暂不支持',unavailable:'检测不可用'} as const;
const pathText={none:'尚未指定',scanning:'正在识别…',recognized:'已识别',file:'已选择文件',directory:'已选择目录',unavailable:'路径不可用'} as const;

/** Per-owned-dialog controller. A host explicitly supplies one private port.
 * No desktop session discovery, transport fallback, or optimistic save. */
@Injectable()
export class NativeAddAgentStore implements OnDestroy{
 private readonly current=signal<NativeAddAgentSnapshot|null>(null);
 private readonly phaseState=signal<'waiting'|'ready'|'handoff'|'unavailable'>('waiting');
 private port?:NativeAddAgentPort;
 private epoch=0;
 private lastRevision=0;
 private lastHostName:string|null=null;
 private readAbort?:AbortController;
 private commandAbort?:AbortController;
 private reading=false;
 private readTask?:Promise<boolean>;
 private closed=false;
 readonly name=signal('');
 readonly recognition=signal<BuiltinPreset|''>('');
 readonly phase=this.phaseState.asReadonly();
 readonly view=computed(()=>{
   const s=this.current();if(!s)return null;
   const recognized=this.recognition(),chosen=recognized!==''&&s.recognized.includes(recognized);
   return {source:s,preset:names[s.preset],status:status[s.status],path:pathText[s.pathState],manual:s.preset==='custom',
     recognized:s.recognized.map(p=>({id:p,label:names[p]})),argumentCount:s.argumentCount,commands:s.commands,
     apply:chosen||s.commands.apply&&(s.preset!=='custom'||validAddAgentName(this.name()))};
 });
 attach(port:NativeAddAgentPort):boolean{
   if(this.closed||this.port||!addAgentScope(port.scope))return false;
   this.port=port;this.epoch++;this.phaseState.set('waiting');return true;
 }
 // An absent/invalid explicit owner is not a loading state.
 unavailableWithoutOwner():void{if(!this.port)this.fail();}
 refresh():Promise<boolean>{
   if(this.readTask)return this.readTask;
   const task=this.performRead();this.readTask=task;
   void task.finally(()=>{if(this.readTask===task)this.readTask=undefined;});
   return task;
 }
 private async performRead():Promise<boolean>{
   const port=this.port,epoch=this.epoch;if(!port||this.closed||this.reading||this.phaseState()==='handoff'||this.phaseState()==='unavailable')return false;
   const abort=new AbortController();this.readAbort=abort;this.reading=true;
   try{
     const raw=await port.read(abort.signal);
     if(this.closed||port!==this.port||epoch!==this.epoch||abort.signal.aborted)return false;
     const next=decodeNativeAddAgentSnapshot(raw,port.scope);if(!next){this.fail();return false}
     if(next.revision<this.lastRevision)return false;
     if(next.revision===this.lastRevision){
       const old=this.current();
       // Equal revision must be exactly the same closed publication.
       if(!old||JSON.stringify(old)!==JSON.stringify(next)){this.fail();return false}
       return true;
     }
     if(this.lastRevision===0||this.name()===(this.lastHostName??''))this.name.set(next.name??'');
     if(this.recognition()!==''&&!next.recognized.includes(this.recognition() as BuiltinPreset))this.recognition.set('');
     this.lastHostName=next.name;this.lastRevision=next.revision;this.current.set(next);this.phaseState.set('ready');return true;
   }catch{
     if(port===this.port&&epoch===this.epoch&&!abort.signal.aborted)this.fail();
     return false;
   }finally{
     if(this.readAbort===abort){this.readAbort=undefined;this.reading=false;}
   }
 }
 /** Host explicitly resumes only after native picker/form returns. Never poll
  * through an admitted close/install/auth/probe handoff, never retry a wire. */
 resume():boolean{
   if(this.closed||!this.port||this.phaseState()!=='handoff'||this.commandAbort)return false;
   this.phaseState.set('waiting');return true;
 }
 async submit(action:Action,shown:NativeAddAgentSnapshot,event:Event):Promise<boolean>{
   if(!event.isTrusted)return false;
   // A read already issued by the metadata poll may settle first. Recheck
   // the same shown source, never abort its physical lane or replay a click.
   const inFlight=this.readTask;if(inFlight)await inFlight;
   const port=this.port,current=this.current();if(this.closed||!port||this.phaseState()!=='ready'||current!==shown)return false;
   let command:NativeAddAgentCommand;
   if(action==='apply'){
     const picked=this.recognition();
     command=shown.preset==='custom'&&picked!==''?{kind:'apply_detected',preset:picked}:
        shown.preset==='custom'?{kind:'apply',name:this.name()}:{kind:'apply'};
   }else if(action==='cancel')command={kind:action};
   else{const draftName=this.name();command={kind:action,...(shown.preset==='custom'&&draftName!==(shown.name??'')&&(draftName===''||validAddAgentName(draftName))?{name:draftName}:{})};}
   const intent=matchNativeAddAgentIntent(shown,{version:1,scope:port.scope,expectedRevision:shown.revision,requestId:crypto.randomUUID(),command});
   if(!intent)return false;
   // Consume before post, even if the physical owner resolves synchronously.
   this.current.set(null);this.phaseState.set('handoff');this.readAbort?.abort();this.readAbort=undefined;this.reading=false;
   this.epoch++;const epoch=this.epoch,abort=new AbortController();this.commandAbort=abort;
   try{await port.command(intent,abort.signal);return !this.closed&&this.port===port&&this.epoch===epoch&&!abort.signal.aborted;}
   catch{if(!this.closed&&this.port===port&&this.epoch===epoch)this.fail();return false}
   finally{if(this.commandAbort===abort)this.commandAbort=undefined;}
 }
 private fail():void{
   this.current.set(null);this.phaseState.set('unavailable');this.name.set('');this.recognition.set('');this.lastHostName=null;
 }
 ngOnDestroy():void{
   this.closed=true;this.epoch++;this.readAbort?.abort();this.commandAbort?.abort();this.port=undefined;this.fail();
 }
}
