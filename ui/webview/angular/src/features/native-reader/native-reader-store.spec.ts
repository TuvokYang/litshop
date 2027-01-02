import {TestBed} from '@angular/core/testing';
import {describe,expect,it} from 'vitest';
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
  for(const changes of [{kind:'rich_note'},{handle:'/owner/Paper.pdf'},{title:'C:\\private\\Paper.pdf'},{attachmentId:'actual-attachment'},{path:'workspace/Paper.pdf'}]){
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
 it('emits one exact flat native intent per live choice and never claims opening after transport admission',()=>{
  const {store,edge,sent,receive}=setup(true);edge('ready');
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
});
