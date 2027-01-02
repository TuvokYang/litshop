import {TestBed} from '@angular/core/testing';
import {describe,expect,it,vi} from 'vitest';
import {decodeLibraryHostMessage,type LibraryIntent,type LibrarySnapshot} from '../../../../src/library-contracts.js';
import {NativeReaderStore,NATIVE_READER_OWNER_PORT,type NativeReaderOwnerPort} from './native-reader-store';
import {decodeNativeReaderReply,type NativeReaderOpen} from './native-reader-contract';

const item={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'Verified item',revision:'18446744073709551615'};
const owner='321e1794-9eeb-4f19-b41a-1aa1ac00c499',pdf='321e1794-9eeb-4f19-b41a-1aa1ac00c497',html='321e1794-9eeb-4f19-b41a-1aa1ac00c496';
const listing:LibrarySnapshot={viewRevision:7,locale:'en-US',mode:'list_detail',items:[item],canSelect:true,canSearch:false,hasMore:false,canReviewMetadata:false};
const intent:LibraryIntent={version:1,type:'library.intent',expectedViewRevision:7,requestId:'one',command:{kind:'select_item',itemId:item.id,expectedRevision:item.revision}};
const nativeReader={owner,viewRevision:12,itemId:item.id,itemRevision:item.revision,choices:[{handle:pdf,title:'Paper.pdf',kind:'pdf'},{handle:html,title:'Document.html',kind:'publication'}],truncated:false};
const response={version:1,type:'library.snapshot',snapshot:{viewRevision:8,locale:'en-US',mode:'detail',items:[],selectedItemId:item.id,
 detail:{summary:item,creators:[],attachments:2,notes:1,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,nativeReader}};
function setup(throws=false){
 let listener:((raw:unknown)=>void)|undefined;
 const sent:NativeReaderOpen[]=[];
 const port:NativeReaderOwnerPort={postMessage(wire){sent.push(wire);if(throws)throw Error('uncertain');},
 subscribe(callback){listener=callback;return()=>{listener=undefined;};}};
 TestBed.configureTestingModule({providers:[NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:port}]});
 const store=TestBed.inject(NativeReaderStore);
 return {store,sent,edge:(kind:'ready'|'clear')=>listener?.({version:1,type:'workbench.reader.'+kind}),receive:(raw:unknown)=>listener?.(raw)};
}

describe('scoped private native reader presentation adapter (not physical reader acceptance)',()=>{
 it('uses explicit private owner port, validates actual same-row metadata, and leaves ordinary HTTP decoder strict',()=>{
  expect(decodeLibraryHostMessage(response)).toBeUndefined();
  const parsed=decodeNativeReaderReply(response,item,false);expect(parsed?.reader?.choices).toHaveLength(2);
  expect(parsed?.metadata.snapshot).not.toHaveProperty('nativeReader');
  TestBed.configureTestingModule({providers:[NativeReaderStore]});
  const disconnected=TestBed.inject(NativeReaderStore);
  expect(disconnected.beginSelection(listing,intent)).toBeUndefined();expect(disconnected.view()).toBeNull();
  expect(disconnected.openDocument(1,pdf,{isTrusted:true})).toBe(false);
 });
 it('strips invalid native extensions without deriving an attachment from counts, notes, paths or filenames',()=>{
  for(const changes of [{kind:'unsupported'},{handle:'/owner/Paper.pdf'},{title:'C:\\private\\Paper.pdf'},{attachmentId:'actual-attachment'},{path:'workspace/Paper.pdf'}]){
   const bad={...response,snapshot:{...response.snapshot,nativeReader:{...nativeReader,choices:[{...nativeReader.choices[0],...changes}]}}};
   const reply=decodeNativeReaderReply(bad,item,false);expect(reply?.metadata).toBeDefined();expect(reply?.reader).toBeUndefined();
  }
  expect(decodeNativeReaderReply({...response,snapshot:{...response.snapshot,detail:{...response.snapshot.detail,summary:{...item,revision:'3'}}}},item,false)).toBeUndefined();
  expect(decodeNativeReaderReply(response,item,true)).toBeUndefined();
 });
 it('requires real ready edge before the exact read and invalidates stale responses/controls on new read or ready',()=>{
  const {store,edge,sent}=setup();
  const noReady=store.beginSelection(listing,intent)!;edge('ready');
  expect(store.completeSelection(noReady,response)).toBeDefined();expect(store.view()).toBeNull();
  const older=store.beginSelection(listing,intent)!,current=store.beginSelection(listing,intent)!;
  expect(store.completeSelection(older,response)).toBeUndefined();
  expect(store.completeSelection(current,response)).toBeDefined();
  expect(store.view()?.serial).toBe(current.serial);
  const oldEpoch=store.readinessEpoch();edge('ready');expect(store.readinessEpoch()).toBeGreaterThan(oldEpoch);expect(store.view()).toBeNull();
  expect(store.openDocument(current.serial,pdf,{isTrusted:true})).toBe(false);
  expect(sent).toHaveLength(0);
 });
 it('validates distinct default and real note aliases, including metadata-only references',()=>{
  const defaultHandle='321e1794-9eeb-4f19-b41a-1aa1ac00c495',note='321e1794-9eeb-4f19-b41a-1aa1ac00c494';
  const extended={...response,snapshot:{...response.snapshot,nativeReader:{...nativeReader,defaultHandle,choices:[{handle:note,title:'Real note',kind:'rich_note'}]}}};
  expect(decodeLibraryHostMessage(extended)).toBeUndefined();
  expect(decodeNativeReaderReply(extended,item,false)?.reader?.defaultHandle).toBe(defaultHandle);
  const wrongCount={...extended,snapshot:{...extended.snapshot,detail:{...extended.snapshot.detail,notes:0}}};
  expect(decodeNativeReaderReply(wrongCount,item,false)?.reader).toBeUndefined();
  const duplicate={...extended,snapshot:{...extended.snapshot,nativeReader:{...extended.snapshot.nativeReader,defaultHandle:note}}};
  expect(decodeNativeReaderReply(duplicate,item,false)?.reader).toBeUndefined();
  const onlyDefault={...extended,snapshot:{...extended.snapshot,detail:{...extended.snapshot.detail,attachments:0,notes:0},
   nativeReader:{...extended.snapshot.nativeReader,choices:[]}}};
  expect(decodeNativeReaderReply(onlyDefault,item,false)?.reader?.defaultHandle).toBe(defaultHandle);
  const {store,edge,sent}=setup();edge('ready');
  const ticket=store.beginSelection(listing,intent)!;store.completeSelection(ticket,extended);
  expect(sent).toHaveLength(0);expect(store.view()?.defaultAvailable).toBe(true);
  expect(store.openDocument(ticket.serial,note,{isTrusted:true})).toBe(true);expect(sent[0]?.target).toBe(note);
 });
 it('opens last view exactly once for that same trusted row selection, never an automatic or stale selection',()=>{
  const defaultHandle='321e1794-9eeb-4f19-b41a-1aa1ac00c495';
  const extended={...response,snapshot:{...response.snapshot,nativeReader:{...nativeReader,defaultHandle}}};
  const {store,edge,sent,receive}=setup();edge('ready');
  const startup=store.beginSelection(listing,intent)!;store.completeSelection(startup,extended);expect(sent).toHaveLength(0);
  const synthetic=store.beginSelection(listing,intent,new Event('click'))!;store.completeSelection(synthetic,extended);expect(sent).toHaveLength(0);
  const stale=store.beginSelection(listing,intent,{isTrusted:true})!;
  const automatic=store.beginSelection(listing,intent)!;
  expect(store.completeSelection(stale,extended)).toBeUndefined();store.completeSelection(automatic,extended);expect(sent).toHaveLength(0);
  const gesture=store.beginSelection(listing,intent,{isTrusted:true})!;
  store.completeSelection(gesture,extended);
  expect(sent.map(x=>x.target)).toEqual([defaultHandle]);expect(store.opening()).toBe(true);
  expect(store.beginSelection(listing,intent,{isTrusted:true})).toBeUndefined();
  expect(store.completeSelection(gesture,extended)).toBeUndefined();expect(sent).toHaveLength(1);
  receive({version:1,type:'workbench.reader.result',requestId:1,outcome:'rejected'});expect(store.opening()).toBe(false);
  // A later deliberate same-row click gets a fresh receipt; no retry/reuse.
  const fresh=store.beginSelection(listing,intent,{isTrusted:true})!;store.completeSelection(fresh,extended);
  expect(sent.map(x=>x.requestId)).toEqual([1,2]);
  edge('clear');expect(store.opening()).toBe(false);expect(store.view()).toBeNull();
 });
 it('emits one exact flat native intent per live choice and never claims opening after transport admission',()=>{
  const {store,edge,sent,receive}=setup();edge('ready');
  const ticket=store.beginSelection(listing,intent)!;store.completeSelection(ticket,response);
  // An actual DOM-generated synthetic event is untrusted; verify it cannot post.
  expect(store.openDocument(ticket.serial,pdf,new Event('click'))).toBe(false);
  expect(store.openDocument(ticket.serial,'some-path',{isTrusted:true})).toBe(false);
  // This fixture stands in for the explicit trusted UI activation flag only;
  // actual one-click physical ReaderJob admission requires native acceptance.
  expect(store.openDocument(ticket.serial,pdf,{isTrusted:true})).toBe(true);
  expect(sent).toEqual([{version:1,type:'workbench.reader.intent',requestId:1,kind:'open_native_document',
   itemId:item.id,expectedRevision:item.revision,readerOwner:owner,readerViewRevision:12,target:pdf}]);
  expect(store.view()).toBeNull();expect(store.admission()).toBeNull();
  expect(store.openDocument(ticket.serial,html,{isTrusted:true})).toBe(false);
  receive({version:1,type:'workbench.reader.result',requestId:2,outcome:'admitted'});expect(store.admission()).toBeNull();
  receive({version:1,type:'workbench.reader.result',requestId:1,outcome:'admitted'});expect(store.admission()).toBe('admitted');
  expect(store.view()).toBeNull();expect(sent).toHaveLength(1);
 });
 it('a throwing native send retires only the consumed request, unlocks navigation and never retries',()=>{
  const {store,edge,sent,receive}=setup(true);edge('ready');
  const ticket=store.beginSelection(listing,intent)!;store.completeSelection(ticket,response);
  expect(store.openDocument(ticket.serial,pdf,{isTrusted:true})).toBe(true);
  expect(store.opening()).toBe(false);expect(store.view()).toBeNull();expect(store.admission()).toBe('unavailable');expect(store.notice()).toBe('unavailable');
  receive({version:1,type:'workbench.reader.result',requestId:1,outcome:'admitted'});
  expect(store.admission()).toBe('unavailable');expect(sent).toHaveLength(1);
  expect(store.beginSelection(listing,intent)).toBeDefined();
 });
 it('bounds a vanished receipt, clears the short notice, ignores late receipts and cancels stale timers on lifecycle changes',()=>{
  vi.useFakeTimers();
  try{
   const {store,edge,sent,receive}=setup();edge('ready');
   const ticket=store.beginSelection(listing,intent)!;store.completeSelection(ticket,response);
   expect(store.openDocument(ticket.serial,pdf,{isTrusted:true})).toBe(true);
   vi.advanceTimersByTime(11999);expect(store.opening()).toBe(true);
   vi.advanceTimersByTime(1);expect(store.opening()).toBe(false);expect(store.notice()).toBe('unavailable');expect(store.view()).toBeNull();
   receive({version:1,type:'workbench.reader.result',requestId:1,outcome:'admitted'});
   expect(store.admission()).toBe('unavailable');expect(sent).toHaveLength(1);
   vi.advanceTimersByTime(8000);expect(store.notice()).toBeNull();
   const fresh=store.beginSelection(listing,intent)!;store.completeSelection(fresh,response);
   expect(store.openDocument(fresh.serial,html,{isTrusted:true})).toBe(true);
   edge('clear');vi.advanceTimersByTime(20000);
   expect(store.opening()).toBe(false);expect(store.admission()).toBeNull();expect(store.notice()).toBeNull();expect(sent.map(x=>x.requestId)).toEqual([1,2]);
  }finally{vi.useRealTimers();}
 });

 it('rejects malformed actual owner edges, consumes before a synchronous post and ignores an old result or death callback',()=>{
  let deliver:((raw:unknown)=>void)|undefined,closed=0,reentered:boolean|undefined;
  const sent:NativeReaderOpen[]=[];
  let serial=0;let store:NativeReaderStore;
  const port:NativeReaderOwnerPort={subscribe(callback){deliver=callback;return()=>{closed++;}},
   postMessage(wire){sent.push(wire);
    if(wire.requestId===1)reentered=store.openDocument(serial,pdf,{isTrusted:true});
   }};
  TestBed.configureTestingModule({providers:[NativeReaderStore,{provide:NATIVE_READER_OWNER_PORT,useValue:port}]});
  store=TestBed.inject(NativeReaderStore);
  const edge=(raw:unknown)=>deliver!(raw);
  edge({version:1,type:'workbench.reader.ready',extra:true});expect(store.connected()).toBe(false);
  edge({version:1,type:'workbench.reader.ready'});const firstEpoch=store.readinessEpoch();
  const first=store.beginSelection(listing,intent)!;serial=first.serial;
  store.completeSelection(first,response);
  edge({version:1,type:'workbench.reader.clear',extra:true});expect(store.view()?.serial).toBe(serial);
  expect(store.openDocument(serial,pdf,{isTrusted:true})).toBe(true);expect(reentered).toBe(false);expect(sent).toHaveLength(1);
  edge({version:1,type:'workbench.reader.result',requestId:1,outcome:'admitted',path:'/private'});expect(store.opening()).toBe(true);
  edge({version:1,type:'workbench.reader.ready'});expect(store.readinessEpoch()).toBeGreaterThan(firstEpoch);
  expect(store.view()).toBeNull();expect(store.openDocument(serial,pdf,{isTrusted:true})).toBe(false);
  const next=store.beginSelection(listing,intent)!;
  const newer={...response,snapshot:{...response.snapshot,nativeReader:{...nativeReader,owner:'321e1794-9eeb-4f19-b41a-1aa1ac00c493',viewRevision:13}}};
  store.completeSelection(next,newer);expect(store.openDocument(next.serial,pdf,{isTrusted:true})).toBe(true);
  edge({version:1,type:'workbench.reader.result',requestId:1,outcome:'rejected'});expect(store.opening()).toBe(true);expect(store.admission()).toBeNull();
  edge({version:1,type:'workbench.reader.result',requestId:2,outcome:'admitted'});expect(store.admission()).toBe('admitted');expect(store.opening()).toBe(false);
  expect(store.openDocument(next.serial,pdf,{isTrusted:true})).toBe(false);expect(sent.map(wire=>wire.requestId)).toEqual([1,2]);
  TestBed.resetTestingModule();expect(closed).toBe(1);
  // Deliberately call a callback kept by the fake boundary after unsubscribe.
  // A late WebView IPC event must not revive the destroyed service.
  edge({version:1,type:'workbench.reader.ready'});expect(store.connected()).toBe(false);expect(store.view()).toBeNull();
  expect(store.beginSelection(listing,intent)).toBeUndefined();expect(sent).toHaveLength(2);
 });

 it('binds private saved records to the exact independently numbered local presentation only',()=>{
  const {store,edge}=setup();edge('ready');
  const ticket=store.beginSelection(listing,intent)!;
  const privateReply={...response,snapshot:{...response.snapshot,viewRevision:200,nativeInspector:{itemId:item.id,itemRevision:item.revision,viewRevision:200,summary:{rows:[],partial:false},dialogue:{rows:[],partial:false},notes:{rows:[{text:'Actual saved note',partial:false}],partial:false}}}};
  const owner=store.completeSelection(ticket,privateReply)!.snapshot;
  const displayed={...owner,viewRevision:9,mode:'list_detail' as const,items:[item],canSelect:true};
  expect(store.view()?.inspector).toBeUndefined();
  store.bindInspectorPresentation({...owner,viewRevision:201},displayed);
  expect(store.view()?.inspector).toBeUndefined();
  store.bindInspectorPresentation(owner,displayed);
  expect(store.view()?.inspector?.notes.rows[0]?.text).toBe('Actual saved note');
  expect(store.view()?.inspectorDisplayRevision).toBe(9);
  store.invalidateBeforeRead();expect(store.view()).toBeNull();
 });

});
