// Synthetic local peer for lifecycle/negative tests. Never shipped in the extension.
import path from 'node:path';
import { FrameDecoder, encode, PreviewAvailability, DocumentKind, MutationDisposition } from '../src/rpc';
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
const cap=()=>reply('capabilities',{protocolVersion:1,libraryRead:true,maxFrameBytes:512*1024,maxPage:64,hostPdfPreview:PreviewAvailability.UNSUPPORTED,...((activeWriter&&mode!=='writer-denied')||mode==='unsolicited-writer'?{mutation:true,committedEventPoll:true,ownerSession:owner}:{})});
let pending:any;let saved:any;let seq=0n;const epoch='4a2c5014-6277-4506-8c92-fbd5ac47b082';const sha='1'.repeat(64);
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
    if(!activeWriter||!pending||method.value.ownerSession!==owner||method.value.reviewId!==pending.reviewId)process.exit(99);
    pending=undefined;reply('completed',{});return;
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
