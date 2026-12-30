// Synthetic local peer for lifecycle/negative tests. Never shipped in the extension.
import path from 'node:path';
import { FrameDecoder, encode, PreviewAvailability, DocumentKind } from '../src/rpc';
const args=process.argv.slice(2);
if(args.length!==2||args[0]!=='--library'||!path.isAbsolute(args[1]))process.exit(91);
const mode=path.basename(args[1]);
let id=0n;let reverseId=0n;
const reply=(case_: 'capabilities'|'itemPage',value:object,forcedId=id)=>{
  process.stdout.write(encode({direction:{case:'applicationResponse',value:{requestId:forcedId,result:{case:case_,value}} as never}}));
};
const cap=()=>reply('capabilities',{protocolVersion:1,libraryRead:true,maxFrameBytes:512*1024,maxPage:64,hostPdfPreview:PreviewAvailability.UNSUPPORTED});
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
  if(d.value.method.case==='listLibrary'||d.value.method.case==='searchLibrary'){
    reply('itemPage',{items:[{id:'00000000-0000-0000-0000-000000000001',title:'Synthetic item',revision:7n}]});return;
  }
  process.exit(95);
});
process.stdin.on('data',data=>decoder.feed(data));
process.stdin.on('end',()=>process.exit(0));
