import {test} from 'node:test';
import assert from 'node:assert/strict';
import {BrowserNotificationInbox,notificationText,notificationSource,notificationFocusAfterUpdate} from '../dist/browser-notifications.js';
test('preview inbox retains classified real errors and their source after a transient expires',()=>{
 const n=new BrowserNotificationInbox();
 assert.equal(n.badge,'normal');assert.equal(n.history.length,0);
 n.record('http-stale','library',1000);assert.equal(n.badge,'warning');assert.equal(n.transient(8999).category,'http-stale');assert.equal(n.transient(9000),undefined);
 n.record('transport','research',10000);assert.equal(n.badge,'error');assert.equal(n.transient(29999).source,'research');assert.equal(n.transient(30000),undefined);
 assert.deepEqual(n.history.map(e=>e.source),['research','library']);
 assert.match(notificationText(n.history[0],'en-US'),/Unable to connect/);assert.match(notificationText(n.history[1],'zh-CN'),/数据已变化/);
 assert.equal(notificationSource(n.history[0].source,'zh-CN'),'研究');assert.equal(notificationSource(n.history[1].source,'zh-CN'),'文献库');
});
test('mute suppresses only transient display, retains source/severity and open inbox updates without new unread',()=>{
 const n=new BrowserNotificationInbox();n.record('projection','library',100);n.show();assert.equal(n.badge,'normal');assert.equal(n.transient(100),undefined);
 n.record('too-large','research',200);assert.equal(n.history.length,2);assert.equal(n.badge,'normal');assert.equal(n.transient(200),undefined);
 n.toggleMuted();n.hide();n.record('invalid-json','research',300);assert.equal(n.badge,'error');assert.equal(n.transient(300),undefined);
 n.toggleMuted();assert.equal(n.transient(300),undefined);n.record('http-stale','workbench',400);assert.equal(n.badge,'error');
 n.remove(n.history[1].id);assert.equal(n.badge,'warning');n.remove(n.history[0].id);assert.equal(n.badge,'normal');assert.equal(n.transient(401),undefined);
 n.clear();assert.equal(n.history.length,0);assert.equal(n.badge,'normal');
});
test('history remains bounded and drops the oldest entry rather than losing new events',()=>{
 const n=new BrowserNotificationInbox();for(let i=1;i<=70;i++)n.record('http-unavailable','library',i);
 assert.equal(n.history.length,64);assert.equal(n.history[0].time,70);assert.equal(n.history.at(-1).time,7);
 n.dismissTransient();assert.equal(n.transient(70),undefined);assert.equal(n.history.length,64);
});

 test('focus follows exact entry across a new arrival, nearest remaining row on removal, and never steals outside focus',()=>{
 const focus={action:'remove',id:10,index:0};
 assert.deepEqual(notificationFocusAfterUpdate(focus,[11,10,9]),{action:'remove',id:10,index:1});
 assert.deepEqual(notificationFocusAfterUpdate({action:'remove',id:10,index:1},[11,9]),{action:'remove',id:9,index:1});
 assert.deepEqual(notificationFocusAfterUpdate({action:'remove',id:9,index:1},[11]),{action:'remove',id:11,index:0});
 assert.deepEqual(notificationFocusAfterUpdate(focus,[]),{action:'close'});
 assert.deepEqual(notificationFocusAfterUpdate({action:'clear'},[10]),{action:'clear'});
 assert.deepEqual(notificationFocusAfterUpdate({action:'clear'},[]),{action:'close'});
 assert.deepEqual(notificationFocusAfterUpdate({action:'mute'},[10]),{action:'mute'});
 assert.deepEqual(notificationFocusAfterUpdate({action:'close'},[10]),{action:'close'});
 assert.equal(notificationFocusAfterUpdate(undefined,[11,10]),undefined);
});

test('reload reset is a specific transient warning and retained in the notification inbox',()=>{
 const inbox=new BrowserNotificationInbox();inbox.record('library-reload-reset','library',1000);
 assert.equal(inbox.badge,'warning');assert.match(notificationText(inbox.history[0],'zh-CN'),/文献浏览位置未能完整恢复/);
 assert.equal(inbox.transient(9000),undefined);assert.equal(inbox.history[0].source,'library');
});
