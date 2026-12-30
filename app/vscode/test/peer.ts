// Synthetic local peer for lifecycle/negative tests. Never shipped in the extension.
import path from 'node:path';
import {createHash} from 'node:crypto';
import {create,toBinary} from '@bufbuild/protobuf';
import {ReviewMetadataMutationSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import { FrameDecoder, encode, PreviewAvailability, DocumentKind, MutationDisposition, RecoveryState, RecoveryAction } from '../src/rpc';
const args=process.argv.slice(2);
if((args.length!==2&&args.length!==4)||args[0]!=='--library'||!path.isAbsolute(args[1]))process.exit(91);
const writer=args.length===4&&args[2]==='--metadata-writes'&&args[3]==='allow';
if(args.length===4&&!writer)process.exit(91);
const mode=path.basename(args[1]);
let id=0n;let reverseId=0n;
const reply=(case_: string,value:object,forcedId=id)=>{
  process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId:forcedId,result:{case:case_,value}} as never}}));
};
const owner='e0f8d148-203a-4077-8f65-0e7b652e5315';
let activeWriter=writer;
const cap=()=>reply('capabilities',{protocolVersion:1,libraryRead:true,maxFrameBytes:512*1024,maxPage:64,hostPdfPreview:PreviewAvailability.UNSUPPORTED,...((activeWriter&&mode!=='writer-denied')||mode==='unsolicited-writer'?{mutation:true,committedEventPoll:true,ownerSession:owner,metadataRecovery:mode.startsWith('recovery')&&mode!=='recovery-legacy'}:{})});
let pending:any;let recoveryPending:any;let recoveryStatus:any;let saved:any;let seq=0n;const epoch='4a2c5014-6277-4506-8c92-fbd5ac47b082';const sha='1'.repeat(64);
const fixedItem={id:'00000000-0000-0000-0000-000000000001',title:'Synthetic item',revision:7n};
const editable={title:fixedItem.title,creators:['Synthetic author'],tags:[],collections:[]};
const decoder=new FrameDecoder(frame=>{
  const d=frame.direction;
  if(d.case==='hostResponse'){
    if(d.value.requestId!==reverseId||d.value.result.case!=='preview'||d.value.result.value.availability!==PreviewAvailability.UNSUPPORTED)process.exit(92);
    cap();return;
  }
  if(d.case!=='applicationRequest'||d.value.requestId<=id)process.exit(93);
  id=d.value.requestId;
  if(d.value.method.case==='initialize'){
    if(d.value.method.value.protocolVersion!==1||!d.value.method.value.host?.previewCapability||d.value.method.value.host.openDocument)process.exit(94);
    if(mode==='hang-init')return;
    reverseId=1n;
    process.stdout.write(encode({direction:{case:'hostRequest',value:{requestId:reverseId,method:{case:'previewCapability',value:{kind:DocumentKind.PDF}}}}}));
    return;
  }
  if(mode==='hang')return;
  if(mode==='exit')process.exit(0);
  if(mode==='wrong-id'){reply('itemPage',{items:[]},id+1n);return;}
  if(mode==='oversize'){process.stdout.write(Buffer.from([0,8,0,1]));return;}
  if(mode==='duplicate-id'){process.stdout.write(Buffer.from([0,0,0,8,0x12,0x06,0x08,1,0x08,2,0x22,0]));return;}
  const method=d.value.method;
  if(method.case==='capabilities'){cap();return;}
  if(method.case==='getItem'){reply('itemDetail',{summary:fixedItem,editable:activeWriter?editable:undefined,manifestSha256:activeWriter?sha:''});return;}
  if(method.case==='inspectMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||v.ownerSession!==owner||!mode.startsWith('recovery')||mode==='recovery-legacy')process.exit(108);
    if(v.original){
      if(v.original.ownerSession!==owner||v.original.operationId!==v.operationId)process.exit(109);
      const original=create(ReviewMetadataMutationSchema,{...v.original,ownerSession:''});
      const exact=createHash('sha256').update('litshop-metadata-rpc-v1\0').update(toBinary(ReviewMetadataMutationSchema,original)).digest('hex');
      if(exact!==v.expectedReviewSha256)process.exit(109);
    }
    if(saved?.operationId===v.operationId){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.COMMITTED,action:RecoveryAction.NONE,stateSha256:'4'.repeat(64),existing:saved,currentItem:saved.item,currentManifestSha256:'2'.repeat(64),current:{title:saved.item.title}};
    }else if(mode==='recovery-nojournal'){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.NO_JOURNAL,action:RecoveryAction.NONE,stateSha256:'3'.repeat(64)};
    }else if(mode==='recovery-original'&&!v.original){
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.PENDING,action:RecoveryAction.NONE,stateSha256:'3'.repeat(64),requiresOriginalProposal:true};
    }else{
      const after=v.original?.operation.case==='create'?v.original.operation.value.after:{title:'Native interrupted synthetic'};
      recoveryStatus={operationId:v.operationId,reviewSha256:v.expectedReviewSha256,state:RecoveryState.PENDING,action:mode==='recovery-finalize'?RecoveryAction.FINALIZE_EDIT_RECEIPT:RecoveryAction.RESUME_CREATE,stateSha256:'3'.repeat(64),after,plannedItemId:fixedItem.id,nativeJournalSha256:'5'.repeat(64)};
    }
    reply('recoveryStatus',recoveryStatus);return;
  }
  if(method.case==='reviewMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||!recoveryStatus||!v.inspect||v.inspect.ownerSession!==owner||v.inspect.operationId!==recoveryStatus.operationId||v.inspect.expectedReviewSha256!==recoveryStatus.reviewSha256||v.expectedStateSha256!==recoveryStatus.stateSha256||recoveryStatus.action===RecoveryAction.NONE)process.exit(110);
    const status=mode==='recovery-tamper'?{...recoveryStatus,after:{title:'Unreviewed edit'}}:mode==='recovery-stale'?{...recoveryStatus,stateSha256:'9'.repeat(64)}:recoveryStatus;
    recoveryPending={status,recoveryId:'recover-'+id.toString()};reply('recoveryReview',recoveryPending);return;
  }
  if(method.case==='commitMetadataRecovery'){
    const v=method.value;
    if(!activeWriter||!recoveryPending||v.ownerSession!==owner||v.recoveryId!==recoveryPending.recoveryId||v.stateSha256!==recoveryPending.status.stateSha256)process.exit(111);
    if(mode==='recovery-unknown')process.exit(0);
    saved={operationId:recoveryPending.status.operationId,reviewSha256:recoveryPending.status.reviewSha256,disposition:mode==='recovery-finalize'?MutationDisposition.ALREADY_COMMITTED:MutationDisposition.COMMITTED,item:{...fixedItem,title:recoveryPending.status.after.title,revision:8n}};
    if(mode!=='recovery-finalize')seq++;
    recoveryPending=undefined;
    const status={operationId:saved.operationId,reviewSha256:saved.reviewSha256,state:RecoveryState.COMMITTED,action:RecoveryAction.NONE,stateSha256:'4'.repeat(64),existing:saved,currentItem:saved.item,currentManifestSha256:'2'.repeat(64),current:{title:saved.item.title}};
    reply('recoveryOutcome',{status,receipt:saved});return;
  }
  if(method.case==='reviewMetadata'){
    if(!activeWriter||method.value.ownerSession!==owner)process.exit(96);
    const operation=method.value.operation;
    if(saved?.operationId===method.value.operationId){
      reply('mutationReview',{operationId:saved.operationId,reviewSha256:sha,existing:saved});return;
    }
    if(operation.case!=='create'&&operation.case!=='edit')process.exit(97);
    if(operation.case==='edit'&&(operation.value.itemId!==fixedItem.id||operation.value.expectedRevision!==7n||operation.value.expectedManifestSha256!==sha))process.exit(97);
    const after=mode==='wrong-review'?{...operation.value.after,title:'Altered review'}:operation.value.after;
    pending={operationId:method.value.operationId,reviewId:'review-'+id.toString(),reviewSha256:sha,after,...(operation.case==='edit'?{before:editable,itemId:fixedItem.id,expectedRevision:7n,expectedManifestSha256:sha}:{})};
    reply('mutationReview',pending);return;
  }
  if(method.case==='commitMetadata'){
    if(!activeWriter||!pending||method.value.ownerSession!==owner||method.value.reviewId!==pending.reviewId||method.value.reviewSha256!==sha)process.exit(98);
    if(mode==='unknown-commit')process.exit(0);
    saved={operationId:pending.operationId,disposition:MutationDisposition.COMMITTED,item:{...fixedItem,title:pending.after.title,revision:8n},reviewSha256:sha};
    seq++;pending=undefined;reply('mutationReceipt',saved);return;
  }
  if(method.case==='cancelReview'){
    if(!activeWriter||method.value.ownerSession!==owner)process.exit(99);
    if(recoveryPending?.recoveryId===method.value.reviewId)recoveryPending=undefined;
    else if(pending?.reviewId===method.value.reviewId)pending=undefined;
    else process.exit(99);
    reply('completed',{});return;
  }
  if(method.case==='revokeWriter'){
    if(method.value.ownerSession!==owner||!activeWriter)process.exit(100);
    activeWriter=false;pending=undefined;reply('completed',{});return;
  }
  if(method.case==='pollCommittedEvents'){
    if(!activeWriter||method.value.ownerSession!==owner||method.value.limit!==64)process.exit(101);
    const after=method.value.after;
    if(!after||after.epoch!==epoch){reply('committedEvents',{resetRequired:true,cursor:{epoch,sequence:seq},events:[]});return;}
    if(after.sequence===seq){reply('committedEvents',{cursor:{epoch,sequence:seq},events:[]});return;}
    reply('committedEvents',{cursor:{epoch,sequence:seq},events:[{sequence:mode==='event-gap'?seq+1n:seq,receipt:saved}]});return;
  }
  if(d.value.method.case==='listLibrary'||d.value.method.case==='searchLibrary'){
    reply('itemPage',{items:[{id:'00000000-0000-0000-0000-000000000001',title:'Synthetic item',revision:7n}]});return;
  }
  process.exit(95);
});
process.stdin.on('data',data=>decoder.feed(data));
process.stdin.on('end',()=>process.exit(0));
