import test from 'node:test';import assert from 'node:assert/strict';
import {boardHistoryRows} from '../dist/research-task-history.js';
const t=(id,status,createdMs,endedMs)=>({id:'task:'+id,title:id,task:{id,title:id,status,todoCounts:{done:0,total:0},times:{createdMs,endedMs},actualAgent:{name:'Verified actor',role:'researcher'}}});
test('history orders verified creation times newest first, retains terminal tasks, no guessed time or role',()=>{
 const nodes=[t('old','completed',1000,2000),t('unknown','pending',undefined),t('new','invalidated',4000,5000),{id:'coordinator:main',title:'Coordinator',coordinator:{conversationId:'main',phase:'closed'}}];
 const rows=boardHistoryRows(nodes);assert.deepEqual(rows.map(r=>r.id),['new','old','unknown','main']);assert.equal(rows[0].createdMs,4000);assert.equal(rows[0].endedMs,5000);assert.equal(rows[0].role,'researcher');assert.equal(rows[0].status,'invalidated');assert.equal(rows[2].createdMs,undefined);assert.equal(rows[3].createdMs,undefined);assert.equal(rows[3].status,'closed');assert.equal(rows[3].kind,'coordinator');
});
