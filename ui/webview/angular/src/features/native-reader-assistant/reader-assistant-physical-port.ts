import {InjectionToken} from '@angular/core';
import {decodeReaderAssistantSnapshot} from './reader-assistant-contract';
import type {NativeReaderAssistantPort,ReaderAssistantCommand,ReaderAssistantSnapshot} from './reader-assistant-contract';
export const NATIVE_READER_ASSISTANT_UNCHANGED=Symbol('unchanged exact native reading projection');
export const NATIVE_READER_ASSISTANT_URL='https://litshop.localhost/reader-assistant/assistant.html';
type Read={version:1;type:'reader.assistant.owner.read';binding:string;requestId:number};
type Command={version:1;type:'reader.assistant.owner.command';binding:string;requestId:number;intent:ReaderAssistantCommand};
interface PhysicalPort {
  postMessage(message:Read|Command):void;
  addEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
  removeEventListener(type:'message',listener:(event:{data:unknown})=>void):void;
}
type Pending={kind:'read'|'command';id:number;resolve:(value:unknown)=>void;reject:(error:Error)=>void;cancel:()=>void};
const record=(v:unknown):v is Record<string,unknown>=>v!==null&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,keys:readonly string[])=>Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const bindingToken=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v)&&/[^0]/.test(v);
const uuid=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(v);
export const NATIVE_READER_ASSISTANT_PORT=new InjectionToken<NativeReaderAssistantPort>('Private physical reading assistant owner');
/** One originating native child document. Never imported from browser.ts,
 * public HTTP or VS Code; no fallback endpoint or generic IPC. */
export class NativeReaderAssistantPhysicalPort implements NativeReaderAssistantPort{
  private binding:string|null=null;
  private nativeScope:string|null=null;
  private disposed=false;
  private seq=0;
  private pending:Pending|null=null;
  private cached:ReaderAssistantSnapshot|null=null;
  private tail:Promise<unknown>=Promise.resolve();
  private readyResolve!:()=>void;
  private readyReject!:(error:Error)=>void;
  private readonly readyPromise=new Promise<void>((resolve,reject)=>{this.readyResolve=resolve;this.readyReject=reject;});
  private constructor(private readonly port:PhysicalPort,private readonly currentDocument:()=>boolean,private readonly detach:()=>void){}
  static prepare(win:Window,doc:Document):NativeReaderAssistantPhysicalPort|undefined{
    const current=()=>doc.URL===NATIVE_READER_ASSISTANT_URL&&doc.defaultView===win&&win.top===win;
    try{
      if(!current())return;
      const transport=(win as unknown as {chrome?:{webview?:PhysicalPort}}).chrome?.webview;
      if(!transport||typeof transport.postMessage!=='function'||typeof transport.addEventListener!=='function'||typeof transport.removeEventListener!=='function')return;
      let owner:NativeReaderAssistantPhysicalPort|undefined;
      const receive=(e:{data:unknown})=>owner?.receive(e.data);
      owner=new NativeReaderAssistantPhysicalPort(transport,current,()=>transport.removeEventListener('message',receive));
      transport.addEventListener('message',receive);
      return owner;
    }catch{return;}
  }
  get scope():string{return this.nativeScope??''}
  ready():Promise<void>{return this.readyPromise;}
  current():boolean{return !this.disposed&&this.currentDocument()&&!!this.binding&&!!this.nativeScope;}
  private receive(raw:unknown):void{
    if(this.disposed||!this.currentDocument()||!record(raw)||raw.version!==1)return;
    if(raw.type==='reader.assistant.owner.ready'&&exact(raw,['version','type','binding','scope'])){
      if(this.binding||!bindingToken(raw.binding)||!uuid(raw.scope))return;
      this.binding=raw.binding;this.nativeScope=raw.scope;this.readyResolve();return;
    }
    if(!this.binding||raw.binding!==this.binding)return;
    if(raw.type==='reader.assistant.owner.clear'&&exact(raw,['version','type','binding'])){this.dispose();return;}
    const p=this.pending;if(!p||raw.requestId!==p.id)return;
    if(p.kind==='read'&&raw.type==='reader.assistant.owner.snapshot'&&exact(raw,['version','type','binding','requestId','snapshot'])){
      const snap=decodeReaderAssistantSnapshot(raw.snapshot,this.scope);
      if(!snap||this.cached&&BigInt(snap.revision)<BigInt(this.cached.revision)){this.dispose();return;}
      this.cached=snap;this.finish(snap);return;
    }
    if(p.kind==='read'&&raw.type==='reader.assistant.owner.unchanged'&&exact(raw,['version','type','binding','requestId'])){
      if(!this.cached){this.dispose();return;}this.finish(NATIVE_READER_ASSISTANT_UNCHANGED);return;
    }
    if(p.kind==='command'&&raw.type==='reader.assistant.owner.command-result'&&exact(raw,['version','type','binding','requestId','accepted'])&&typeof raw.accepted==='boolean'){
      // Accepted means only dispatch to the existing native review/stop.
      // Retire the cached offer on either result; next read is authoritative.
      this.cached=null;
      if(raw.accepted)this.finish(undefined);else this.finish(undefined,new Error('Reading assistant action rejected'));
      return;
    }
    this.dispose();
  }
  private finish(value:unknown,error?:Error):void{
    const p=this.pending;if(!p)return;
    this.pending=null;p.cancel();
    if(error)p.reject(error);else p.resolve(value);
  }
  private request(kind:'read'|'command',signal:AbortSignal,intent?:ReaderAssistantCommand):Promise<unknown>{
    const run=()=>new Promise<unknown>((resolve,reject)=>{
      if(!this.current()||signal.aborted||this.pending||this.seq>=Number.MAX_SAFE_INTEGER){
        reject(new Error('Reading assistant owner unavailable'));return;
      }
      const id=++this.seq;
      const abort=()=>this.dispose();
      const timer=setTimeout(()=>this.dispose(),12000);
      signal.addEventListener('abort',abort,{once:true});
      this.pending={kind,id,resolve,reject,cancel:()=>{clearTimeout(timer);signal.removeEventListener('abort',abort);}};
      try{
        if(kind==='read')this.port.postMessage({version:1,type:'reader.assistant.owner.read',binding:this.binding!,requestId:id});
        else this.port.postMessage({version:1,type:'reader.assistant.owner.command',binding:this.binding!,requestId:id,intent:intent!});
      }catch{this.dispose();}
    });
    const next=this.tail.then(run,run);
    this.tail=next.then(()=>undefined,()=>undefined);return next;
  }
  read(signal:AbortSignal):Promise<unknown>{return this.request('read',signal);}
  async command(command:ReaderAssistantCommand,signal:AbortSignal):Promise<void>{
    if(command.scope!==this.scope)throw new Error('Reading assistant owner changed');
    await this.request('command',signal,command);
  }
  dispose():void{
    if(this.disposed)return;
    this.disposed=true;this.binding=null;this.nativeScope=null;this.cached=null;
    this.finish(undefined,new Error('Reading assistant owner retired'));
    this.readyReject(new Error('Reading assistant owner retired'));
    try{this.detach();}catch{/* native child still owns retirement */}
  }
}
export const prepareNativeReaderAssistantPort=NativeReaderAssistantPhysicalPort.prepare;
