import test from 'node:test';
import assert from 'node:assert/strict';
import {BrowserNotificationInbox,NativeNotificationInbox,decodeNativeNotificationSnapshot,notificationFocusAfterUpdate,notificationText,notificationSource} from '../dist/browser-notifications.js';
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
