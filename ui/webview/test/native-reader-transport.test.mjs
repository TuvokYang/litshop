import test from 'node:test';
import assert from 'node:assert/strict';
import {NativeReaderTransport,connectNativeReader} from '../dist/native-reader-transport.js';
import {BrowserReadHost} from '../dist/browser-host.js';
import {matchLibraryIntent,decodeLibraryHostMessage} from '../dist/library-contracts.js';

const item={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'Selected paper',revision:'5'};
const reader={owner:'12345678-aaaa-4bbb-8ccc-123456789abc',viewRevision:7,itemId:item.id,itemRevision:item.revision,
 choices:[{handle:'12345678-aaaa-4bbb-9ccc-123456789abc',title:'Paper.pdf',kind:'pdf'}],truncated:false};
const detail={summary:item,creators:[],attachments:1,notes:0,annotations:0};
const snapshot={viewRevision:8,locale:'zh-CN',mode:'detail',items:[],selectedItemId:item.id,detail,canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,nativeReader:reader};
const command={kind:'open_native_document',itemId:item.id,expectedRevision:item.revision,readerOwner:reader.owner,readerViewRevision:reader.viewRevision,target:reader.choices[0].handle};
function fixture(){
 let listener;const sent=[],edges=[];let removed=false,throwPost=false;
 const port={postMessage(wire){sent.push(wire);if(throwPost)throw Error('uncertain')},
 addEventListener(type,fn){assert.equal(type,'message');listener=fn},
 removeEventListener(type,fn){assert.equal(type,'message');assert.equal(fn,listener);removed=true}};
 const bridge=new NativeReaderTransport(port,edge=>edges.push(edge));
 return {port,bridge,sent,edges,receive:data=>listener({data}),failPost(){throwPost=true},get removed(){return removed}};
}
const ready={version:1,type:'workbench.reader.ready'},clear={version:1,type:'workbench.reader.clear'};
const result=(requestId,outcome)=>({version:1,type:'workbench.reader.result',requestId,outcome});

test('native reader retains only current ready selected-row choices; exact one-use closed intent',()=>{
 const f=fixture();const {bridge:b}=f;
 assert.equal(b.present(undefined,reader),undefined);
 f.receive({...ready,extra:true});assert.equal(b.epoch(),undefined);
 f.receive(ready);const first=b.epoch();assert.equal(first,1);
 assert.equal(b.present(first,reader),reader);
 for(const patch of [{itemId:'foreign'},{expectedRevision:'6'},{readerOwner:'foreign'},{readerViewRevision:8},{target:'foreign'}]){
  assert.equal(b.dispatch({...command,...patch},()=>assert.fail('not current')),false);
 }
 let consumed=false;
 assert.equal(b.dispatch(command,()=>{consumed=true;assert.equal(b.dispatch(command,()=>{}),false)}),true);
 assert(consumed);assert.deepEqual(f.sent,[{version:1,type:'workbench.reader.intent',requestId:1,...command}]);
 f.receive(result(1,'admitted'));assert.equal(b.dispatch(command,()=>{}),false,'admitted is not a second open capability');
 // A deliberate physical conceal may have forfeited clear. A fresh ready
 // must still retire the old generation and require a current read.
 f.receive(ready);assert.equal(b.epoch(),2);
 assert.equal(b.present(first,reader),undefined);
 assert.equal(b.dispatch(command,()=>{}),false);
 const newer={...reader,owner:'12345678-aaaa-4bbb-abcc-123456789abc',viewRevision:8};
 assert.equal(b.present(2,newer),newer);
 f.receive(result(1,'rejected'));
 assert.equal(b.dispatch(command,()=>{}),false);
 const next={...command,readerOwner:newer.owner,readerViewRevision:8};
 f.failPost();assert.equal(b.dispatch(next,()=>{}),true);
 assert.equal(f.sent.at(-1).requestId,2);assert.equal(b.dispatch(next,()=>{}),false,'uncertain post is never retried');
 f.receive(clear);assert.equal(b.epoch(),undefined);
 assert.deepEqual(f.edges,['ready','ready','clear']);
 b.dispose();assert(f.removed);f.receive(ready);assert.equal(b.epoch(),undefined);
});

test('private bridge exact top document; ordinary browser, aliases and iframe have no physical lane',()=>{
 const f=fixture();const win={chrome:{webview:f.port}};win.top=win;
 for(const URL of ['http://127.0.0.1/browser.html','https://litshop.localhost/browser.html?x=1','https://litshop.localhost/browser.html#x','https://litshop.localhost:443/browser.html'])
  assert.equal(connectNativeReader(win,{URL},()=>{}),undefined);
 assert.equal(connectNativeReader({top:win,chrome:win.chrome},{URL:'https://litshop.localhost/browser.html'},()=>{}),undefined);
 const accepted=connectNativeReader(win,{URL:'https://litshop.localhost/browser.html'},()=>{});
 assert(accepted);accepted.dispose();
});

test('actual native read decoder preserves exact detail-only projection and matches current visible row',async()=>{
 const message={version:1,type:'library.snapshot',snapshot};const reply=async()=>Response.json(message);
 const native=BrowserReadHost.nativeRead(reply);const retained=await native.selectItem(item);
 assert.deepEqual(retained.snapshot.nativeReader,reader);
 const list={...retained.snapshot,viewRevision:9,mode:'list_detail',items:[item],canSelect:true};
 assert.equal(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:list}),undefined,'generic decoder cannot expose native choices');
 const visible=decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:list},true);
 assert(visible);
 const intent={version:1,type:'library.intent',expectedViewRevision:9,requestId:'library-1',command};
 assert.deepEqual(matchLibraryIntent(visible.snapshot,intent,true),command);
 assert.equal(matchLibraryIntent(snapshot,intent,true),undefined,'transport-only reply cannot issue open');
 assert.equal(matchLibraryIntent(visible.snapshot,{...intent,expectedViewRevision:8},true),undefined);
 assert.equal(matchLibraryIntent(visible.snapshot,{...intent,command:{...command,path:'/private'}},true),undefined);
 assert.equal(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:{...list,items:[{...item,revision:'6'}]}},true),undefined);
 await assert.rejects(new BrowserReadHost(reply).selectItem(item),'ordinary preview cannot expose native choices');
 await assert.rejects(BrowserReadHost.nativeRead(async()=>Response.json({version:1,type:'library.snapshot',snapshot:list})).selectItem(item),'native reply must be detail-only');
});
