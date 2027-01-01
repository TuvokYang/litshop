import {decodeTaskCardDetailQuery,decodeTaskCardDetailReply,type TaskCardDetail,type TaskCardDetailQuery,type TaskCardDetailRequest} from './task-card-details.js';
/** Actual local VS Code host request/reply adapter. Cancellation is local
 * presentation only: the host's read continues or is discarded by its own
 * scope fence, no task selection is changed and no tool permission granted. */
export class TaskCardDetailClient{
 private pending?:{request:TaskCardDetailRequest;finish:(value?:TaskCardDetail)=>void};private counter=0;
 constructor(private readonly send:(request:TaskCardDetailRequest)=>void){}
 load=(query:TaskCardDetailQuery,signal:AbortSignal):Promise<TaskCardDetail|undefined>=>{
  const q=decodeTaskCardDetailQuery(query);if(!q||signal.aborted)return Promise.resolve(undefined);this.cancel();const request:TaskCardDetailRequest={version:1,type:'research.task-card-details.request',requestId:'card-detail-'+(++this.counter),query:q};
  return new Promise(resolve=>{let done=false;const finish=(value?:TaskCardDetail)=>{if(done)return;done=true;clearTimeout(timer);signal.removeEventListener('abort',abort);if(this.pending?.request===request)this.pending=undefined;resolve(value)},abort=()=>finish();const timer=setTimeout(()=>finish(),15000);this.pending={request,finish};signal.addEventListener('abort',abort,{once:true});try{if(signal.aborted)finish();else this.send(request)}catch{finish()}});
 };
 receive(raw:unknown):boolean{const pending=this.pending;if(!pending)return false;const message=decodeTaskCardDetailReply(raw,pending.request);if(!message)return false;pending.finish(message.detail);return true;}
 cancel(){this.pending?.finish()}
}
