import {decodeNativeAddAgentSnapshot,matchNativeAddAgentIntent} from './native-add-agent-contract';
import type {NativeAddAgentPort,NativeAddAgentIntent,NativeAddAgentSnapshot} from './native-add-agent-contract';
export const NATIVE_ADD_AGENT_URL='https://litshop.localhost/add-agent/add.html';
type Read={version:1;type:'add.agent.owner.read';binding:string;requestId:number};
type Command={version:1;type:'add.agent.owner.command';binding:string;requestId:number;intent:NativeAddAgentIntent};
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
/** One originating native child document. Never imported from browser.ts,
 * public HTTP or VS Code; no fallback endpoint or generic IPC. */
export class NativeAddAgentPhysicalPort implements NativeAddAgentPort{
  private binding:string|null=null;
  private nativeScope:string|null=null;
  private disposed=false;
  private commandSpent=false;
  private seq=0;
  private pending:Pending|null=null;
  private cached:NativeAddAgentSnapshot|null=null;
  private tail:Promise<unknown>=Promise.resolve();
  private readyResolve!:()=>void;
  private readyReject!:(error:Error)=>void;
  private readonly readyPromise=new Promise<void>((resolve,reject)=>{this.readyResolve=resolve;this.readyReject=reject;});
  private constructor(private readonly port:PhysicalPort,private readonly currentDocument:()=>boolean,private readonly detach:()=>void){}
  static prepare(win:Window,doc:Document):NativeAddAgentPhysicalPort|undefined{
    const current=()=>doc.URL===NATIVE_ADD_AGENT_URL&&doc.defaultView===win&&win.top===win;
    try{
      if(!current())return;
      const transport=(win as unknown as {chrome?:{webview?:PhysicalPort}}).chrome?.webview;
      if(!transport||typeof transport.postMessage!=='function'||typeof transport.addEventListener!=='function'||typeof transport.removeEventListener!=='function')return;
      let owner:NativeAddAgentPhysicalPort|undefined;
      const receive=(e:{data:unknown})=>owner?.receive(e.data);
      owner=new NativeAddAgentPhysicalPort(transport,current,()=>transport.removeEventListener('message',receive));
      transport.addEventListener('message',receive);
      return owner;
    }catch{return;}
  }
  get scope():string{return this.nativeScope??''}
  ready():Promise<void>{return this.readyPromise;}
  current():boolean{return !this.disposed&&this.currentDocument()&&!!this.binding&&!!this.nativeScope;}
  private receive(raw:unknown):void{
    if(this.disposed||!this.currentDocument()||!record(raw)||raw.version!==1)return;
    if(raw.type==='add.agent.owner.ready'&&exact(raw,['version','type','binding','scope'])){
      if(this.binding||!bindingToken(raw.binding)||!uuid(raw.scope))return;
      this.binding=raw.binding;this.nativeScope=raw.scope;this.readyResolve();return;
    }
    if(!this.binding||raw.binding!==this.binding)return;
    if(raw.type==='add.agent.owner.clear'&&exact(raw,['version','type','binding'])){this.dispose();return;}
    const p=this.pending;if(!p||raw.requestId!==p.id)return;
    if(p.kind==='read'&&raw.type==='add.agent.owner.snapshot'&&exact(raw,['version','type','binding','requestId','snapshot'])){
      const snap=decodeNativeAddAgentSnapshot(raw.snapshot,this.scope);
      if(!snap||this.cached&&(snap.revision<this.cached.revision||snap.revision===this.cached.revision&&JSON.stringify(snap)!==JSON.stringify(this.cached))){this.dispose();return;}
      this.cached=snap;this.finish(snap);return;
    }
    if(p.kind==='command'&&raw.type==='add.agent.owner.command-result'&&exact(raw,['version','type','binding','requestId','accepted'])&&typeof raw.accepted==='boolean'){
      // Acceptance only spends the prepared physical handoff. The closed
      // document never gets a second action; actual native review/save follows.
      this.cached=null;
      if(raw.accepted)this.finish(undefined);else this.finish(undefined,new Error('Add Agent action rejected'));
      return;
    }
    this.dispose();
  }
  private finish(value:unknown,error?:Error):void{
    const p=this.pending;if(!p)return;
    this.pending=null;p.cancel();
    if(error)p.reject(error);else p.resolve(value);
  }
  private request(kind:'read'|'command',signal:AbortSignal,intent?:NativeAddAgentIntent):Promise<unknown>{
    const run=()=>new Promise<unknown>((resolve,reject)=>{
      if(!this.current()||signal.aborted||this.pending||this.commandSpent||this.seq>=Number.MAX_SAFE_INTEGER){
        reject(new Error('Add Agent owner unavailable'));return;
      }
      if(kind==='command'){if(!this.cached||!matchNativeAddAgentIntent(this.cached,intent)){reject(new Error('Add Agent draft changed'));return}this.commandSpent=true;}
      const id=++this.seq;
      const abort=()=>this.dispose();
      const timer=setTimeout(()=>this.dispose(),12000);
      signal.addEventListener('abort',abort,{once:true});
      this.pending={kind,id,resolve,reject,cancel:()=>{clearTimeout(timer);signal.removeEventListener('abort',abort);}};
      try{
        if(kind==='read')this.port.postMessage({version:1,type:'add.agent.owner.read',binding:this.binding!,requestId:id});
        else this.port.postMessage({version:1,type:'add.agent.owner.command',binding:this.binding!,requestId:id,intent:intent!});
      }catch{this.dispose();}
    });
    const next=this.tail.then(run,run);
    this.tail=next.then(()=>undefined,()=>undefined);return next;
  }
  read(signal:AbortSignal):Promise<unknown>{return this.request('read',signal);}
  async command(command:NativeAddAgentIntent,signal:AbortSignal):Promise<void>{
    if(command.scope!==this.scope)throw new Error('Add Agent owner changed');
    await this.request('command',signal,command);
  }
  dispose():void{
    if(this.disposed)return;
    this.disposed=true;this.binding=null;this.nativeScope=null;this.cached=null;
    this.finish(undefined,new Error('Add Agent owner retired'));
    this.readyReject(new Error('Add Agent owner retired'));
    try{this.detach();}catch{/* native child still owns retirement */}
  }
}
export const prepareNativeAddAgentPort=NativeAddAgentPhysicalPort.prepare;
