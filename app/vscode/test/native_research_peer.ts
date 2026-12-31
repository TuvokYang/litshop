// Framed local test peer for the native research TS adapter (not an ACP provider).
import {readFileSync,appendFileSync} from 'node:fs';
import path from 'node:path';
import {createHash,randomUUID} from 'node:crypto';
import {create,toBinary,type MessageInitShape} from '@bufbuild/protobuf';
import {encode,FrameDecoder,MAX_FRAME} from '../src/rpc';
import {ApplicationResponseSchema,NativeResearchControlRequestSchema,ReviewNativeResearchActionSchema,NativeResearchTarget as Target,NativeResearchOperation as Op,IndependentAgentPhase as Phase,ResearchRole,NativeResearchReclaimState as Reclaim,NativeResearchConnectionFailure as ConnectionFailure,IndependentWorkspaceState,type Frame,type NativeResearchControlRequest,type NativeResearchScope} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
const cfg=process.argv[process.argv.indexOf('--native-research-config-root')+1]??process.env.LITSHOP_FIXTURE_CONFIG!,mode=readFileSync(path.join(cfg,'fixture-mode'),'utf8');
const expectedProject=process.argv[process.argv.indexOf('--native-research-project-id')+1],expectedGeneration=BigInt(process.argv[process.argv.indexOf('--native-research-project-generation')+1]);
const owner=randomUUID(),main=randomUUID(),manual=randomUUID(),attempt=randomUUID(),list=randomUUID(),alias=randomUUID();
const sha=(v:Uint8Array)=>createHash('sha256').update(v).digest('hex');let hostId=0n;
interface Actor{conversation:string;epoch?:string;phase:Phase;turn?:bigint;revision:bigint;view?:string;messages:{human:boolean;text:string}[];reclaim?:string;reclaimState:Reclaim}
const actor=(conversation:string):Actor=>({conversation,phase:Phase.DISCONNECTED,revision:1n,messages:[],reclaimState:Reclaim.UNSPECIFIED});const primary=actor(main),historical=actor(manual);
const a=(s:NativeResearchScope)=>{if(s.ownerSession!==owner||s.projectId!==expectedProject||s.projectGeneration!==expectedGeneration)throw Error('bad startup identity');return s.target===Target.MAIN?primary:historical};
const response=(id:bigint,result:NonNullable<MessageInitShape<typeof ApplicationResponseSchema>['result']>)=>process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId:id,result}}}));
let pending:{id:bigint;request:NativeResearchControlRequest;reviewId:string;requestSha256:string;reviewSha256:string}|undefined;
function handle(f:Frame){
 if(f.direction.case==='applicationRequest'){
  const {requestId,method:m}=f.direction.value;
  if(m.case==='initialize')response(requestId,{case:'capabilities',value:{protocolVersion:1,libraryRead:true,maxFrameBytes:MAX_FRAME,maxPage:64,nativeResearchOwner:true,nativeResearchSession:owner}});
  else if(m.case==='nativeResearchProfiles'){
   const s=m.value.scope!;a(s);response(requestId,{case:'nativeResearchProfiles',value:{scope:s,listId:list,profiles:[{selectionId:alias,profileRevision:7n,name:'Reviewed Agent',role:s.target===Target.MAIN?ResearchRole.COORDINATOR:ResearchRole.UNSPECIFIED}]}});
  }else if(m.case==='nativeResearchStatus'){
   const s=m.value.scope!,v=a(s);v.view=randomUUID();const active=[Phase.READY,Phase.RUNNING,Phase.OPENING].includes(v.phase);
   response(requestId,{case:'nativeResearchStatus',value:{scope:s,viewId:v.view,revision:v.revision,conversationId:v.conversation,phase:v.phase,sessionEpoch:v.epoch,activeTurn:v.turn,...(v.phase===Phase.RUNNING?{previewText:'Live response'}:{}),canStart:!active,canSend:v.phase===Phase.READY,canStop:v.phase===Phase.RUNNING,canClose:active,canReclaim:s.target===Target.MANUAL&&primary.phase===Phase.READY&&v.phase===Phase.READY&&!v.reclaim,workerReaped:!active,historyRevision:s.target===Target.MANUAL?v.revision:undefined,historyMessageCount:s.target===Target.MANUAL?v.messages.length:0,reclaimId:v.reclaim,reclaimState:v.reclaimState,connectionFailure:v.phase===Phase.FAILED?ConnectionFailure.HANDSHAKE:ConnectionFailure.UNSPECIFIED}});
  }else if(m.case==='nativeResearchHistory'){
   const s=m.value.scope!,v=a(s);if(s.target!==Target.MANUAL||m.value.conversationId!==v.conversation||m.value.expectedRevision!==v.revision)throw Error('wrong manual history');const start=m.value.cursor?.messageIndex??0;
   response(requestId,{case:'nativeResearchHistory',value:{scope:s,history:{summary:{chatId:v.conversation,title:'Saved follow-up',revision:v.revision,messageCount:v.messages.length,workspaceState:IndependentWorkspaceState.UNAVAILABLE},chunks:v.messages.slice(start,start+32).map((x,i)=>({messageIndex:start+i,byteOffset:0,text:x.text,human:x.human,messageComplete:true}))}}});
  }else if(m.case==='nativeResearchControl'){
   const q=m.value,s=q.scope!,v=a(s);if(q.viewId!==v.view||q.expectedRevision!==v.revision||q.sessionEpoch!==v.epoch||q.activeTurn!==v.turn)throw Error('wrong native control witness');
   if(q.operation===Op.START&&(!q.profile||q.profile.listId!==list||q.profile.selectionId!==alias||q.profile.expectedProfileRevision!==7n))throw Error('wrong profile witness');
   const launch=q.operation===Op.START?{profileName:'Reviewed Agent',profileRevision:7n,program:process.execPath,executableSha256:'a'.repeat(64),argv:['acp'],workspace:process.argv[process.argv.indexOf('--native-research-root')+1],environmentRefs:['SERVICE_KEY'],networkSummary:'direct',timeoutSeconds:180n}:undefined;
   const review=create(ReviewNativeResearchActionSchema,{reviewId:randomUUID(),requestSha256:sha(toBinary(NativeResearchControlRequestSchema,q)),scope:mode==='forged'?{...s,projectId:randomUUID()}:s,viewId:q.viewId,expectedRevision:q.expectedRevision,sessionEpoch:q.sessionEpoch,activeTurn:q.activeTurn,operation:q.operation,launch,workflow:q.workflow,...(q.operation===Op.START&&s.target===Target.MAIN?{systemPrompt:'Exact Coordinator prompt'}:{}),...(q.operation===Op.START&&s.target===Target.MANUAL?{sourceAttemptId:attempt}:{}),...(q.operation===Op.SEND||q.operation===Op.RECLAIM?{projectedText:'guarded owner input'}:{})});review.reviewSha256=sha(toBinary(ReviewNativeResearchActionSchema,review));pending={id:requestId,request:q,reviewId:review.reviewId,requestSha256:review.requestSha256,reviewSha256:review.reviewSha256};process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:++hostId,method:{case:'reviewNativeResearchAction',value:review}}}}));
  }else throw Error('unexpected fixture method');
 }else if(f.direction.case==='hostResponse'&&pending){
  const p=pending,r=f.direction.value.result;pending=undefined;if(r.case!=='nativeResearchActionDecision'||r.value.reviewId!==p.reviewId||r.value.reviewSha256!==p.reviewSha256||r.value.requestSha256!==p.requestSha256)throw Error('bad review receipt');const q=p.request,v=a(q.scope!);
  appendFileSync(path.join(cfg,'receipts'),q.scope!.target+':'+q.operation+':'+r.value.approved+'\n');if(!r.value.approved){response(p.id,{case:'error',value:{code:-32152,message:'Denied'}});return}
  if(q.operation===Op.START){v.epoch=randomUUID();v.phase=mode==='failed'?Phase.FAILED:Phase.READY}
  if(q.operation===Op.SEND){v.messages.push({human:true,text:q.text!});v.revision++;v.turn=1n;v.phase=Phase.RUNNING}
  if(q.operation===Op.STOP){v.turn=undefined;v.phase=Phase.READY;v.messages.push({human:false,text:'Saved follow-up answer'});v.revision++}
  if(q.operation===Op.CLOSE){v.turn=undefined;v.phase=Phase.CLOSED}
  if(q.operation===Op.RECLAIM){v.reclaim=randomUUID();v.reclaimState=Reclaim.CONSUMED;v.revision++}
  response(p.id,{case:'nativeResearchControlResult',value:{applied:true,historyPersisted:!(q.operation===Op.SEND&&q.scope?.target===Target.MAIN),historyPending:q.operation===Op.SEND&&q.scope?.target===Target.MAIN,...(q.operation===Op.START?{sessionEpoch:v.epoch}:{}),...(q.operation===Op.SEND?{admittedTurn:v.turn}:{}),...(q.operation===Op.RECLAIM?{reclaimId:v.reclaim}:{})}});
 }else throw Error('unexpected fixture frame');
}
const decoder=new FrameDecoder(handle);process.stdin.on('data',b=>decoder.feed(b));process.stdin.once('end',()=>{if(mode==='slow-exit')setTimeout(()=>process.exit(0),120);else process.exit(0)});
