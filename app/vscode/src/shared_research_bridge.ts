// Only the ready handshake is currently supported by the real typed daemon.
// Do not treat a renderer intent as authorization or fabricate a task snapshot.
import type {HostMessage} from '../../../ui/webview/src/contracts';
export type ResearchClear=Extract<HostMessage,{type:'research.clear'}>;
const ready=(value:unknown):boolean=>{
  if(!value||typeof value!=='object'||Array.isArray(value))return false;
  const v=value as Record<string,unknown>;
  return Object.keys(v).length===2&&v.version===1&&v.type==='research.ready';
};
export class SharedResearchBridge{
  private ready=false;
  constructor(private readonly send:(message:ResearchClear)=>void){}
  receive(raw:unknown):boolean{
    if(!ready(raw)||this.ready)return false;
    this.ready=true;this.clear();return true;
  }
  clear(){if(this.ready)this.send({version:1,type:'research.clear'});}
  dispose(){this.ready=false;}
}
