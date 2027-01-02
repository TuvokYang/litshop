import {describe,expect,it,vi} from 'vitest';
import {NATIVE_ARCHIVED_TASK_URL,prepareNativeArchivedTaskPort} from './native-archived-task-port';
import type {PrivateArchivedTaskPort} from './archived-task-owner';
const binding='a'.repeat(64),resultView='1a244cd0-c3a8-4a79-a6ca-72d69b9169de';
const ready={version:1,type:'sealed-task-artifact.ready',binding,resultView};
function fixture(url=NATIVE_ARCHIVED_TASK_URL,top=true){
 let receive:((event:{data:unknown})=>void)|undefined;
 const postMessage=vi.fn(),removeEventListener=vi.fn(()=>{receive=undefined;});
 const webview={postMessage,removeEventListener,addEventListener:vi.fn((_type:'message',cb:(event:{data:unknown})=>void)=>{receive=cb;})};
 const win={chrome:{webview},top:undefined as unknown} as unknown as Window;
 Object.defineProperty(win,'top',{value:top?win:{}});
 const doc={URL:url,defaultView:win} as unknown as Document;
 return {win,doc,postMessage,removeEventListener,emit:(data:unknown)=>receive?.({data})};
}
describe('Exact private archived-task entry port',()=>{
 it('does not install on ordinary HTTP, other private page, query, or subframe',()=>{
  for(const url of [NATIVE_ARCHIVED_TASK_URL+'?result=x','https://litshop.localhost/browser.html','http://127.0.0.1/archived-task/artifacts.html']){
   const f=fixture(url);expect(prepareNativeArchivedTaskPort(f.win,f.doc,vi.fn())).toBeUndefined();
  }
  const frame=fixture(NATIVE_ARCHIVED_TASK_URL,false);expect(prepareNativeArchivedTaskPort(frame.win,frame.doc,vi.fn())).toBeUndefined();
 });
 it('requires actual ready binding, exact initial read, no repeat binding or synthetic click; retires listener',()=>{
  const f=fixture();let actual:PrivateArchivedTaskPort|undefined;
  const callback=vi.fn((port:PrivateArchivedTaskPort)=>{actual=port;});
  const detach=prepareNativeArchivedTaskPort(f.win,f.doc,callback)!;
  f.emit({...ready,path:'secret'});expect(callback).not.toHaveBeenCalled();
  f.emit(ready);expect(callback).toHaveBeenCalledOnce();
  const delivered=vi.fn(),port=actual!;port.attach(delivered);
  expect(f.postMessage).toHaveBeenCalledOnce();expect(f.postMessage).toHaveBeenCalledWith({version:1,type:'sealed-task-artifact.initial',binding,resultView});
  expect(()=>port.attach(delivered)).toThrow();
  f.emit({...ready,binding:'b'.repeat(64)});expect(callback).toHaveBeenCalledOnce();
  expect(port.issue({version:1,type:'sealed-task-artifact.request',binding,resultView,expectedRevision:1,requestId:resultView,command:{kind:'page',page:1}},new MouseEvent('click'))).toBe(false);
  expect(f.postMessage).toHaveBeenCalledOnce();
  port.retire();detach();expect(f.removeEventListener).toHaveBeenCalledOnce();expect(port.current()).toBe(false);
 });
});
