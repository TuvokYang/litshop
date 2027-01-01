// Synthetic native framed peer. It never opens a listener, accesses library
// content, contacts an OAuth client, or belongs to the extension package.
import {readFileSync,appendFileSync} from 'node:fs';
import path from 'node:path';
import {create,toBinary} from '@bufbuild/protobuf';
import {InboundMcpStatusSchema,ReviewInboundMcpControlSchema,InboundMcpEntrySchema,InboundMcpState as State,InboundMcpOperation as Op,type Frame,type ReviewInboundMcpControl} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {encode,FrameDecoder,MAX_FRAME} from '../src/rpc';
const i=process.argv.indexOf('--inbound-mcp-owner-store'),root=process.argv[i+1];
const port=process.argv[process.argv.indexOf('--inbound-mcp-owner-port')+1],resource='http://127.0.0.1:'+port+'/mcp';
const mode=readFileSync(path.join(root,'fixture-mode'),'utf8');
const session='11111111-1111-4111-8111-111111111111',rowId='p:22222222-2222-4222-8222-222222222222';
let view=0,host=0n,state=State.STOPPED,pending=true;
const entry=create(InboundMcpEntrySchema,{id:rowId,value:{case:'pending',value:{clientName:'Synthetic MCP registration',redirectUri:'http://127.0.0.1:38444/callback',scope:'library:read',approvedItems:0n,grantExpiresInSeconds:3600n,refreshAllowed:false,attachmentReadAllowed:false,clientRegistrationSha256:'a'.repeat(64)}}});
const rows=()=>create(InboundMcpStatusSchema,{ownerSession:session,viewId:'33333333-3333-4333-8333-'+String(++view).padStart(12,'0'),resource,state,entries:state===State.RUNNING&&pending?[entry]:[],pendingCount:state===State.RUNNING&&pending?1:0});
let current=rows(),waiting:{id:bigint;review:ReviewInboundMcpControl}|undefined;
const send=(f:Parameters<typeof encode>[0])=>process.stdout.write(encode(f));
const equal=(a:ReviewInboundMcpControl,b:ReviewInboundMcpControl)=>Buffer.from(toBinary(ReviewInboundMcpControlSchema,a)).equals(Buffer.from(toBinary(ReviewInboundMcpControlSchema,b)));
function handle(f:Frame){
  if(f.direction.case==='applicationRequest'){
    const {requestId,method}=f.direction.value;
    if(method.case==='initialize'){
      send({direction:{case:'applicationResponse',value:{requestId,result:{case:'capabilities',value:{protocolVersion:1,libraryRead:true,maxFrameBytes:MAX_FRAME,maxPage:64,inboundMcpOwner:true,inboundMcpSession:session}}}}});
    }else if(method.case==='inboundMcpStatus'){
      current=rows();send({direction:{case:'applicationResponse',value:{requestId,result:{case:'inboundMcpStatus',value:current}}}});
    }else if(method.case==='inboundMcpControl'){
      const request=method.value;host++;
      const target=request.targetId?entry:undefined;
      const review=create(ReviewInboundMcpControlSchema,{reviewId:'44444444-4444-4444-8444-'+String(mode==='replay'?1:host).padStart(12,'0'),requested:request,resource:mode==='forged'?'http://127.0.0.1:9/mcp':resource,entry:target});
      waiting={id:requestId,review};
      if(mode==='result-without-review'){
        send({direction:{case:'applicationResponse',value:{requestId,result:{case:'inboundMcpControlResult',value:{accepted:true}}}}});return;
      }
      send({direction:{case:'hostRequest',value:{requestId:host,method:{case:'reviewInboundMcpControl',value:review}}}});
    }else throw Error('Unknown synthetic request');
  }else if(f.direction.case==='hostResponse'&&waiting){
    const answer=f.direction.value;
    if(answer.requestId!==host||answer.result.case!=='inboundMcpControlDecision'||!answer.result.value.reviewed||!equal(answer.result.value.reviewed,waiting.review))throw Error('Wrong response');
    const confirmed=answer.result.value.confirmed,op=waiting.review.requested!.operation;
    appendFileSync(path.join(root,'fixture-receipts'),op+':'+confirmed+'\n');
    if(confirmed){if(op===Op.START)state=State.RUNNING;else if(op===Op.STOP)state=State.STOPPED;else if(op===Op.APPROVE||op===Op.DENY)pending=false;}
    send({direction:{case:'applicationResponse',value:{requestId:waiting.id,result:{case:'inboundMcpControlResult',value:{accepted:confirmed}}}}});waiting=undefined;
  }else throw Error('Unexpected synthetic direction');
}
const decoder=new FrameDecoder(handle);process.stdin.on('data',c=>decoder.feed(c));process.stdin.once('end',()=>process.exit(0));
