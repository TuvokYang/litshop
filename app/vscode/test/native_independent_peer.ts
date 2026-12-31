// Local typed fixture peer tests the real native HostBridge transport and
// reverse review; no real provider, runtime, credentials or network.
import {readFileSync,appendFileSync} from 'node:fs';
import path from 'node:path';
import {randomUUID,createHash} from 'node:crypto';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {encode,FrameDecoder,MAX_FRAME} from '../src/rpc';
import {NativeIndependentControlRequestSchema,ReviewNativeIndependentAgentActionSchema,ReviewNativeIndependentAgentAuthSchema,ApplicationResponseSchema,IndependentAgentPhase as Phase,IndependentAgentOperation as Op,IndependentAgentOutcome as Outcome,IndependentWorkspaceState, type Frame,type ApplicationResponse,type NativeIndependentControlRequest} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
const cfg=process.argv[process.argv.indexOf('--native-independent-agent-root')+1],mode=readFileSync(path.join(cfg,'fixture-mode'),'utf8');
const owner=randomUUID(),catalog=randomUUID(),list=randomUUID(),alias=randomUUID();let chat:string=randomUUID(),epoch:string|undefined,rev=1n,view=randomUUID(),phase=Phase.DISCONNECTED,turn:bigint|undefined,hostId=0n,authed=false;
let messages:{human:boolean;text:string}[]=[];
const sha=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');
const response=(requestId:bigint,result:NonNullable<MessageInitShape<typeof ApplicationResponseSchema>['result']>)=>process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId,result}}}));
const summary=()=>({chatId:chat,title:'Native typed test',revision:rev,messageCount:messages.length,workspaceState:IndependentWorkspaceState.READY});
function status(id:bigint){
 view=randomUUID();const workerReaped=[Phase.DISCONNECTED,Phase.CLOSED,Phase.FAILED].includes(phase);
 response(id,{case:'nativeIndependentStatus',value:{state:{ownerSession:owner,viewId:view,chatId:chat,catalogRevision:rev,messageCount:messages.length,phase,sessionEpoch:epoch,activeTurn:turn,canStart:workerReaped,canClose:!workerReaped,canSend:phase===Phase.READY,canStop:phase===Phase.RUNNING,workerReaped,archiveFailed:false,lastOutcome:Outcome.UNSPECIFIED},previewTruncated:false}})
}
let pending:{id:bigint;request?:NativeIndependentControlRequest;reviewId:string;reviewSha256:string;requestSha256?:string;choice?:string}|undefined;
function handle(f:Frame){
 if(f.direction.case==='applicationRequest'){
  const {requestId,method:m}=f.direction.value;
  if(m.case==='initialize'){
   const native=!!m.value.host?.nativeIndependentAgentReview;
   // Even a peer advertising this owner lane to an ordinary client must
   // cause the ordinary adapter to refuse, not gain access.
   response(requestId,{case:'capabilities',value:{protocolVersion:1,libraryRead:true,maxFrameBytes:MAX_FRAME,maxPage:64,independentChatRead:true,independentChatCreate:process.argv.includes('--independent-chat-workspace-base'),independentChatSession:catalog,nativeIndependentAgentOwner:true,nativeIndependentAgentSession:owner,nativeIndependentAgentAuth:native}});
  }else if(m.case==='listIndependentChats')response(requestId,{case:'independentChatPage',value:{chats:[summary()]}});
  else if(m.case==='createIndependentChat'){if(!process.argv.includes('--independent-chat-workspace-base')||m.value.ownerSession!==catalog)throw Error('unexpected create');chat=m.value.chatId;response(requestId,{case:'independentChatCreated',value:summary()})}
  else if(m.case==='readIndependentChat'){
   if(m.value.chatId!==chat||m.value.expectedRevision!==rev)throw Error('bad catalog witness');
   const start=m.value.cursor?.messageIndex??0;
   const chunks=messages.slice(start,start+m.value.limit).map((x,i)=>({messageIndex:start+i,byteOffset:0,human:x.human,text:x.text,messageComplete:true}));
   response(requestId,{case:'independentChatHistory',value:{summary:summary(),chunks,...(start+chunks.length<messages.length?{next:{messageIndex:start+chunks.length,byteOffset:0}}:{})}});
  }else if(m.case==='nativeIndependentProfiles'){
   response(requestId,{case:'nativeIndependentProfiles',value:{ownerSession:owner,listId:list,profiles:[{selectionId:alias,profileRevision:7n,name:'Reviewed profile'}]}});
  }else if(m.case==='nativeIndependentStatus'){
   if(phase===Phase.OPENING&&!authed){
    if(m.value.expectedEpoch!==epoch)throw Error('missing local epoch');
    const choice=randomUUID(),review=create(ReviewNativeIndependentAgentAuthSchema,{reviewId:randomUUID(),ownerSession:owner,chatId:chat,sessionEpoch:mode==='forged-auth'?randomUUID():epoch!,choices:[{selectionId:choice,name:'Local auth method'}]});
    review.reviewSha256=sha(toBinary(ReviewNativeIndependentAgentAuthSchema,review));pending={id:requestId,reviewId:review.reviewId,reviewSha256:review.reviewSha256,choice};
    process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:++hostId,method:{case:'reviewNativeIndependentAuth',value:review}}}}));
   }else status(requestId);
  }else if(m.case==='nativeIndependentControl'){
   const q=m.value;
   if(q.ownerSession!==owner||q.chatId!==chat||q.viewId!==view||q.expectedCatalogRevision!==rev||q.sessionEpoch!==epoch||q.activeTurn!==turn)throw Error('bad control witness');
   if(q.operation===Op.START&&(!q.profile||q.profile.listId!==list||q.profile.selectionId!==alias||q.profile.expectedProfileRevision!==7n))throw Error('bad profile witness');
   const launch=q.operation===Op.START?{profileName:'Reviewed profile',profileRevision:7n,program:process.execPath,executableSha256:'a'.repeat(64),argv:['acp'],workspace:path.join(cfg,'reviewed-workspace'),environmentRefs:['SERVICE_KEY'],networkSummary:'direct',timeoutSeconds:180n}:undefined;
   const review=create(ReviewNativeIndependentAgentActionSchema,{reviewId:randomUUID(),ownerSession:owner,requestSha256:sha(toBinary(NativeIndependentControlRequestSchema,q)),chatId:mode==='forged-action'?randomUUID():chat,expectedCatalogRevision:q.expectedCatalogRevision,sessionEpoch:q.sessionEpoch,activeTurn:q.activeTurn,operation:q.operation,launch,...(q.operation===Op.SEND?{projectedText:'guarded owner text'}:{})});
   review.reviewSha256=sha(toBinary(ReviewNativeIndependentAgentActionSchema,review));
   pending={id:requestId,request:q,reviewId:review.reviewId,reviewSha256:review.reviewSha256,requestSha256:review.requestSha256};
   process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:++hostId,method:{case:'reviewNativeIndependentAction',value:review}}}}));
  }else throw Error('unexpected fixture method');
 }else if(f.direction.case==='hostResponse'&&pending){
  const p=pending,r=f.direction.value.result;pending=undefined;
  if(r.case==='nativeIndependentAuthDecision'&&!p.request){
   if(r.value.reviewId!==p.reviewId||r.value.reviewSha256!==p.reviewSha256||r.value.selectedId!==p.choice)throw Error('wrong auth receipt');
   authed=true;phase=Phase.READY;status(p.id);
  }else if(r.case==='nativeIndependentActionDecision'&&p.request){
   if(r.value.reviewId!==p.reviewId||r.value.reviewSha256!==p.reviewSha256||r.value.requestSha256!==p.requestSha256)throw Error('wrong action receipt');
   appendFileSync(path.join(cfg,'native-receipts'),String(p.request.operation)+':'+String(r.value.approved)+'\n');
   if(!r.value.approved){response(p.id,{case:'error',value:{code:-32142,message:'Fixture denied'}});return}
   const op=p.request.operation;
   if(op===Op.START){epoch=randomUUID();phase=Phase.OPENING;authed=false}
   if(op===Op.SEND){messages.push({human:true,text:p.request.text!});rev++;turn=1n;phase=Phase.RUNNING}
   if(op===Op.STOP){turn=undefined;phase=Phase.READY;messages.push({human:false,text:'Fixture paused'});rev++}
   if(op===Op.CLOSE){turn=undefined;phase=Phase.CLOSED}
   response(p.id,{case:'nativeIndependentControlResult',value:{applied:true,historyPersisted:mode!=='archive-failed'||op!==Op.SEND,...(op===Op.START?{sessionEpoch:epoch}:{}),...(op===Op.SEND?{admittedTurn:turn}:{})}});
  }else throw Error('unexpected fixture receipt');
 }else throw Error('unexpected fixture direction');
}
const decoder=new FrameDecoder(handle);process.stdin.on('data',b=>decoder.feed(b));process.stdin.once('end',()=>process.exit(0));
