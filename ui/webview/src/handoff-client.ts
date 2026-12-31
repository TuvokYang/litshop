import {decodeHandoffDetailQuery,type HandoffDetailQuery,type HandoffNavigation} from './handoff-presentation.js';
/** Native read request correlation only. A view replacement does not let a
 * late detail claim a newer card; ResearchView rechecks the exact history. */
export type HandoffNativeRequest={version:1;type:'research.handoff.navigate';requestId:string;query:HandoffNavigation}|{version:1;type:'research.handoff-detail.request';requestId:string;query:HandoffDetailQuery};
export class HandoffClient{
 private next=0;private pending=new Map<string,{resolve:(v:unknown)=>void;timer:ReturnType<typeof setTimeout>}>();
 constructor(private readonly post:(message:HandoffNativeRequest)=>void){}
 navigate=(query:HandoffNavigation)=>this.post({version:1,type:'research.handoff.navigate',requestId:'handoff-'+(++this.next),query});
 load=(query:HandoffDetailQuery):Promise<unknown>=>{
  const q=decodeHandoffDetailQuery(query);if(!q||this.pending.size>=4)return Promise.resolve(undefined);
  return new Promise(resolve=>{
   const requestId='handoff-'+(++this.next),timer=setTimeout(()=>{this.pending.delete(requestId);resolve(undefined)},15000);
   this.pending.set(requestId,{resolve,timer});this.post({version:1,type:'research.handoff-detail.request',requestId,query:q});
  })
 }
 receive(raw:unknown):boolean{
  if(!raw||typeof raw!=='object'||Array.isArray(raw))return false;
  const r=raw as Record<string,unknown>;if(r.version!==1||r.type!=='research.handoff-detail.response'||typeof r.requestId!=='string'||!Object.keys(r).every(k=>['version','type','requestId','detail'].includes(k)))return false;
  const pending=this.pending.get(r.requestId);if(!pending)return true;
  clearTimeout(pending.timer);this.pending.delete(r.requestId);pending.resolve(r.detail);return true;
 }
}
