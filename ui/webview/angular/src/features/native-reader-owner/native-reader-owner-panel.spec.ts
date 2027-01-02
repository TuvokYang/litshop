import {TestBed} from '@angular/core/testing';
import {describe,expect,it,vi} from 'vitest';
import {NATIVE_READER_OWNER_PORT,NativeReaderStore,type NativeReaderOpen,type NativeReaderOwnerPort} from '../native-reader';
import {connectPrivateNativeReader,NATIVE_READER_ENTRY,NATIVE_LIBRARY_READS,PrivateNativeLibraryReads} from './native-library-read';
import {NativeReaderOwnerPanel} from './native-reader-owner-panel';

const first={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c498',title:'First article',revision:'18446744073709551615'};
const second={id:'321e1794-9eeb-4f19-b41a-1aa1ac00c499',title:'Second article',revision:'2'};
const owner='133e1794-9eeb-4f19-b41a-1aa1ac00c499';
const handle=(n:number)=>'321e1794-9eeb-4f19-b41a-'+String(n).padStart(12,'0');
function fixture(){
 let selectCount=0;let listener:((raw:unknown)=>void)|undefined;
 const messages:NativeReaderOpen[]=[];const calls:{route:string;body:unknown}[]=[];
 const read=new PrivateNativeLibraryReads(async(input,opts)=>{
  const route=String(input).slice('/api/preview/'.length),body=typeof opts?.body==='string'?JSON.parse(opts.body):undefined;
  expect(String(input)).toMatch(/^\/api\/preview\//);expect(opts?.credentials).toBe('omit');calls.push({route,body});
  if(route==='capabilities')return Response.json({version:1,readOnly:true,library:true,researchProgress:true,libraryPagination:true});
  if(route==='library')return Response.json({items:[first,second],hasMore:false});
  if(route==='library/select'){
   selectCount++;
   const summary=body.itemId===first.id?first:second,choices=summary===first?
    [{handle:handle(100+selectCount),title:'Paper.pdf',kind:'pdf'}]:
    [{handle:handle(100+selectCount),title:'Supplement.html',kind:'publication'},{handle:handle(200+selectCount),title:'Book.epub',kind:'epub'}];
   expect(body.revision).toBe(summary.revision);
   return Response.json({version:1,type:'library.snapshot',snapshot:{viewRevision:selectCount,locale:'en-US',mode:'detail',items:[],selectedItemId:summary.id,
    detail:{summary,creators:[],attachments:choices.length,notes:1,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false,
    nativeReader:{owner,viewRevision:selectCount,itemId:summary.id,itemRevision:summary.revision,choices,truncated:false}}});
  }
  throw Error('Unreviewed route');
 });
 const readerPort:NativeReaderOwnerPort={postMessage:value=>messages.push(value),subscribe(receive){listener=receive;receive({version:1,type:'workbench.reader.ready'});return()=>{listener=undefined;};}};
 TestBed.configureTestingModule({providers:[{provide:NATIVE_LIBRARY_READS,useValue:read},{provide:NATIVE_READER_OWNER_PORT,useValue:readerPort}]});
 const panel=TestBed.createComponent(NativeReaderOwnerPanel);panel.detectChanges();
 const element=panel.nativeElement as HTMLElement;
 const reader=panel.debugElement.injector.get(NativeReaderStore);
 const settle=async()=>{await panel.whenStable();panel.detectChanges();};
 const wait=async(text:string)=>vi.waitFor(async()=>{await settle();expect(element.querySelector('.library-reader-documents')?.textContent).toContain(text);});
 return {panel,element,reader,calls,messages,settle,wait,edge:(kind:'ready'|'clear')=>listener?.({version:1,type:'workbench.reader.'+kind})};
}

describe('Native owner reader Angular panel via the existing exact private read protocol',()=>{
 it('mounts real selected metadata and actual typed attachment rows inside the shared inspector; list click calls the precise native read',async()=>{
  const f=fixture();await f.wait('Paper.pdf');
  expect(f.element.querySelector('.shared-library-inspector .library-reader-document')?.textContent).toContain('Paper.pdf');
  const rows=f.element.querySelectorAll<HTMLButtonElement>('.lit-row');expect(rows.length).toBe(2);
  rows[1]!.click();await f.wait('Supplement.html');
  expect(f.calls.filter(c=>c.route==='library/select').map(c=>c.body)).toEqual([{itemId:first.id,revision:first.revision},{itemId:second.id,revision:second.revision}]);
  expect(f.element.querySelectorAll('.library-reader-document')).toHaveLength(2);
  expect(f.element.querySelector('.library-reader-documents')?.textContent).toContain('Book.epub');
  expect(f.element.querySelector('.library-reader-documents')?.textContent).not.toContain('Paper.pdf');
  expect(f.element.querySelector('iframe,object,embed')).toBeNull();
  // Real synthetic DOM click is not a trusted physical user event. It is
  // extra to the pure adapter's outbound intent unit checks.
  f.element.querySelector<HTMLButtonElement>('.library-reader-document')!.click();expect(f.messages).toHaveLength(0);
 });
 it('actual clear/ready retires old handles, repeats exactly the current selection, does not auto-open and keeps item selected',async()=>{
  const f=fixture();await f.wait('Paper.pdf');
  f.element.querySelectorAll<HTMLButtonElement>('.lit-row')[1]!.click();await f.wait('Supplement.html');
  const before=f.reader.view()!;
  f.edge('clear');await f.settle();expect(f.element.querySelector('.library-reader-document')).toBeNull();
  f.edge('ready');await f.wait('Supplement.html');
  const after=f.reader.view()!;
  expect(after.serial).not.toBe(before.serial);
  expect(after.choices[0]!.handle).not.toBe(before.choices[0]!.handle);
  expect(f.calls.filter(c=>c.route==='library/select').at(-1)?.body).toEqual({itemId:second.id,revision:second.revision});
  expect(f.messages).toHaveLength(0);
  expect(f.reader.openDocument(before.serial,before.choices[0]!.handle,{isTrusted:true})).toBe(false);
 });
 it('private native binding cannot be discovered on the ordinary browser document',()=>{
  expect(connectPrivateNativeReader(window,document)).toBeUndefined();
 });
 it('private binding buffers only the latest genuine-shaped readiness edge during Angular startup and unsubscribes',()=>{
  let deliver:((event:{data:unknown})=>void)|undefined,removed=0;
  const bridge={postMessage(_message:unknown){},addEventListener(_name:string,fn:typeof deliver){deliver=fn;},
   removeEventListener(_name:string,fn:typeof deliver){expect(fn).toBe(deliver);deliver=undefined;removed++;}};
  // Owner boundary test double, not a physical native WebView acceptance.
  const win={fetch:async()=>Response.json({}),chrome:{webview:bridge}} as unknown as Window;Object.defineProperty(win,'top',{value:win});
  const doc={URL:NATIVE_READER_ENTRY,defaultView:win} as unknown as Document;
  const ports=connectPrivateNativeReader(win,doc)!;
  expect(deliver).toBeDefined();
  deliver?.({data:{version:1,type:'workbench.reader.ready'}});
  deliver?.({data:{version:1,type:'workbench.reader.clear'}});
  deliver?.({data:{version:1,type:'workbench.reader.ready',extra:'rejected'}});
  deliver?.({data:{version:1,type:'workbench.reader.result',requestId:1,outcome:'admitted'}});
  const edges:unknown[]=[];const stop=ports.reader.subscribe(edge=>edges.push(edge));
  expect(edges).toEqual([{version:1,type:'workbench.reader.clear'}]);stop();ports.dispose();expect(removed).toBe(1);
 });

});
