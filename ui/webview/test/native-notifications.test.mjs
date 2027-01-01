import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserNotificationInbox,NativeNotificationInbox,connectNativeWorkbenchNotifications,decodeNativeNotificationSnapshot,notificationFocusAfterUpdate,notificationText,notificationSource} from '../dist/browser-notifications.js';
const scope='a'.repeat(64),epoch='7';
const error={id:'18446744073709551615',source:'library',severity:'error',code:'native-error',time:1700000001000,unread:true};
const warning={id:'0',source:'index',severity:'warning',code:'clear-index-warning',time:null,unread:true};
const view=(revision,patch={})=>({version:1,scope,epoch,revision:String(revision),open:false,muted:false,badge:'error',transientId:error.id,entries:[error,warning],...patch});
test('closed actual native notification DTO preserves opaque ids/source/severity and denies raw fields',()=>{
 assert.deepEqual(decodeNativeNotificationSnapshot(view(1),scope,epoch),view(1));
 assert.equal(notificationSource('index','zh-CN'),'索引');assert.match(notificationText(warning,'en-US'),/Reopen the library/);
 for(const invalid of [
  view(1,{scope:'b'.repeat(64)}),view(1,{epoch:'8'}),view(0),view(1,{revision:'01'}),
  view(1,{entries:[{...error,message:'C:/private/token'}]}),view(1,{entries:[{...error,code:'sk-secret-fixture'}]}),
  view(1,{entries:[{...error,source:'research',code:'clear-index-warning',severity:'warning'}]}),
  view(1,{entries:[error,error]}),view(1,{badge:'normal'}),view(1,{open:true}),view(1,{muted:true}),
  view(1,{transientId:warning.id}),view(1,{entries:[{...error,id:0}]}),view(1,{entries:[{...error,time:9e15}]}),
  view(1,{entries:Array.from({length:65},(_,i)=>({...error,id:String(i)}))}),
 ])assert.equal(decodeNativeNotificationSnapshot(invalid,scope,epoch),undefined);
 const open=view(2,{open:true,badge:'normal',transientId:null,entries:[{...error,unread:false},{...warning,unread:false}]});
 assert.deepEqual(decodeNativeNotificationSnapshot(open,scope,epoch),open);
});
test('native controller never mutates locally; exact owner receipt and new pushes retain actual ids',async()=>{
 let push,resolve,retired=false,changed=0;const intents=[];
 const port={scope,epoch,read:async()=>view(1),subscribe(fn){push=fn;return()=>{retired=true}},action(intent){intents.push(intent);return new Promise(r=>{resolve=r})}};
 const n=new NativeNotificationInbox(port,()=>changed++);
 assert(!n.available);await n.start();assert(n.available);assert.equal(n.badge,'error');assert.equal(n.transient().id,error.id);
 const p=n.command({kind:'toggle'});assert(n.pending&&!n.open);assert.deepEqual(intents[0],{version:1,scope,epoch,revision:'1',command:{kind:'toggle'}});
 assert.equal(await n.command({kind:'mute'}),false);
 push(view(9,{scope:'b'.repeat(64)}));assert(!n.open);
 const opened=view(2,{open:true,badge:'normal',transientId:null,entries:[{...error,unread:false},{...warning,unread:false}]});
 resolve(opened);assert(await p);assert(n.open&&!n.pending);assert.equal(n.badge,'normal');assert.equal(n.history.length,2);
 const remove=n.command({kind:'remove',id:error.id});assert.equal(n.history.length,2);assert.equal(intents[1].revision,'2');
 const next=view(3,{open:true,badge:'normal',transientId:null,entries:[{...warning,unread:false}]});
 const newer=view(4,{open:true,badge:'normal',transientId:null,entries:[{...warning,id:'1',unread:false},{...warning,unread:false}]});
 push(newer);resolve(next);assert(await remove);assert.deepEqual(n.history.map(x=>x.id),['1','0']);
 push(opened);assert.deepEqual(n.history.map(x=>x.id),['1','0']);
 assert.equal(await n.command({kind:'remove',id:error.id}),false);
 n.dispose();push(view(5));assert(retired&&!n.available);assert.equal(await n.command({kind:'toggle'}),false);assert(changed>2);
});
test('stale action cannot masquerade as success or retry; explicit actual read restores exact view',async()=>{
 const intents=[];let read=0;
 const port={scope,epoch,subscribe(){return()=>{}},async read(){read++;return view(1)},async action(intent){intents.push(intent);return view(1)}};
 const n=new NativeNotificationInbox(port,()=>{});await n.start();
 assert.equal(await n.command({kind:'clear'}),false);assert.equal(intents.length,1);assert.equal(read,2);assert(n.available);assert.equal(n.history.length,2);n.dispose();
});
test('unavailable native capability has no green badge, fake history or transient; preview keeps original local model',async()=>{
 const n=new NativeNotificationInbox({scope,epoch,subscribe(){return()=>{}},read:async()=>undefined,action:async()=>{throw Error('must not act')}},()=>{});
 await n.start();assert(!n.available);assert.equal(n.badge,undefined);assert.deepEqual(n.history,[]);assert.equal(n.transient(),undefined);assert.equal(await n.command({kind:'toggle'}),false);
 const preview=new BrowserNotificationInbox();preview.record('transport','research',1234);assert.equal(preview.badge,'error');assert.equal(preview.history[0].id,1);
 assert.equal(notificationText(preview.history[0],'zh-CN'),'无法连接到预览服务。请检查服务是否运行。');
 assert.deepEqual(notificationFocusAfterUpdate({action:'remove',id:'0',index:1},['4','0']),{action:'remove',id:'0',index:1});
 assert.deepEqual(notificationFocusAfterUpdate({action:'remove',id:1,index:0},[2,3]),{action:'remove',id:2,index:0});
 n.dispose();
});

test('physical notify transport binds only an actual host push and uses one correlated private command',async()=>{
 const calls=[];let listener,removed=false,controller,start,restored,attached=0,changes=0;
 const physical={postMessage(v){calls.push(v)},addEventListener(type,fn){assert.equal(type,'message');listener=fn},removeEventListener(type,fn){assert.equal(fn,listener);removed=true}};
 const win={chrome:{webview:physical}};win.top=win;
 assert.equal(connectNativeWorkbenchNotifications(win,{URL:'http://127.0.0.1/browser.html'},()=>{},()=>{}),undefined);
 const frame={chrome:win.chrome,top:win};
 assert.equal(connectNativeWorkbenchNotifications(frame,{URL:'https://litshop.localhost/browser.html'},()=>{},()=>{}),undefined);
 const host=connectNativeWorkbenchNotifications(win,{URL:'https://litshop.localhost/browser.html'},port=>{
  attached++;
  if(!controller){controller=new NativeNotificationInbox(port,()=>changes++);start=controller.start()}
  else{restored=controller.refresh()}
 },()=>controller?.invalidate());
 assert(host&&listener);assert.equal(host.scope,'');assert.equal(calls.length,0);
 const emit=(raw)=>listener({data:raw});
 const send=(snapshot,requestId=null)=>emit({version:1,type:'workbench.notify.snapshot',requestId,snapshot});
 send(view(1),71);assert.equal(attached,0); // no unsolicited reply
 send(view(1,{entries:[{...error,message:'C:/private/token'}]}));assert.equal(attached,0);
 send(view(1));assert.equal(attached,1);assert.equal(host.scope,scope);assert.equal(controller.badge,'error');
 assert.deepEqual(calls,[{version:1,type:'workbench.notify.read',requestId:1}]);
 send(view(55),2);assert.equal(controller.history.length,2);
 send(view(1),1);await start;
 const toggle=controller.command({kind:'toggle'});
 assert.deepEqual(calls[1],{version:1,type:'workbench.notify.intent',requestId:2,scope,epoch,revision:'1',command:'toggle'});
 assert.equal(await controller.command({kind:'mute'}),false);
 assert(!controller.open&&controller.pending);
 const opened=view(2,{open:true,badge:'normal',transientId:null,entries:[{...error,unread:false},{...warning,unread:false}]});
 send(opened,99);assert(!controller.open);
 send(opened,2);assert(await toggle);assert(controller.open);
 const clear=controller.command({kind:'clear'});assert.equal(calls[2].requestId,3);
 assert.equal(calls[2].command,'clear');assert.equal(controller.history.length,2);
 emit({version:1,type:'workbench.notify.clear'});assert(!controller.available);
 const cleared=view(3,{open:true,badge:'normal',transientId:null,entries:[]});
 send(cleared,3);assert.equal(await clear,false);assert(!controller.available);assert.equal(calls.length,3);
 // Same real owner can resume its previous exact view; old correlated
 // replies stay inert. Equal host push cannot revive the inbox without
 // the fresh explicit read from the now-current physical lane.
 send(opened);assert.equal(attached,2);assert(!controller.available);
 assert.deepEqual(calls[3],{version:1,type:'workbench.notify.read',requestId:4});
 send(opened,4);await restored;assert(controller.available&&controller.open);
 assert.equal(controller.history.length,2);assert.equal(calls.filter(v=>v.type==='workbench.notify.intent').length,2);
 send(view(9,{scope:'b'.repeat(64)}));assert(controller.open);
 controller.dispose();host.dispose();assert(removed&&changes>2);
});
test('physical notify unavailable receipt never retries mutation; a real read can restore unchanged owner',async()=>{
 const calls=[];let listener,n,start;const physical={postMessage(x){calls.push(x)},addEventListener(_,fn){listener=fn},removeEventListener(){}};
 const win={chrome:{webview:physical}};win.top=win;
 const host=connectNativeWorkbenchNotifications(win,{URL:'https://litshop.localhost/browser.html'},port=>{n=new NativeNotificationInbox(port,()=>{});start=n.start()},()=>n?.invalidate());
 const send=(value,requestId=null)=>listener({data:{version:1,type:'workbench.notify.snapshot',requestId,snapshot:value}});
 send(view(1));send(view(1),1);await start;
 const p=n.command({kind:'remove',id:warning.id});
 assert.deepEqual(calls[1],{version:1,type:'workbench.notify.intent',requestId:2,scope,epoch,revision:'1',command:'remove',id:warning.id});
 listener({data:{version:1,type:'workbench.notify.unavailable',requestId:2}});
 await new Promise(r=>setImmediate(r));assert(!n.available);
 assert.deepEqual(calls[2],{version:1,type:'workbench.notify.read',requestId:3});
 send(view(1),3);assert.equal(await p,false);assert(n.available);
 assert.equal(calls.filter(v=>v.type==='workbench.notify.intent').length,1);
 n.dispose();host.dispose();
});
