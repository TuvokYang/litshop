import {test} from 'node:test';
import assert from 'node:assert/strict';
import {deriveTodoDisclosure,messagePresentation} from '../dist/research-view.js';
const row=(id,title,status)=>({id,title,status});
test('complete checklist semantics depend on actual host counts, not visible page or empty records',()=>{
 const empty=deriveTodoDisclosure({todos:[]});assert.equal(empty.complete,false);assert.equal(empty.visible,false);assert.equal(empty.showEdge,false);assert.equal(empty.currentTitle,undefined);
 const todos=[row('a','已结束','done'),row('b','待处理','pending'),row('c','正在执行','running'),row('d','已作废','invalidated')];
 const page=deriveTodoDisclosure({todos,progress:{todoCounts:{done:3,total:8}}});assert.deepEqual(page.counts,{done:3,total:8});assert.equal(page.currentTitle,'正在执行');assert.equal(page.showEdge,true);
 const complete=deriveTodoDisclosure({todos:[todos[0]],progress:{todoCounts:{done:10,total:10}}});assert.equal(complete.currentTitle,'进度全部完成');assert.equal(complete.showEdge,false);
 const notComplete=deriveTodoDisclosure({todos:[todos[0]],progress:{todoCounts:{done:1,total:5}}});assert.equal(notComplete.currentTitle,'已结束');assert.equal(notComplete.complete,false);
});
test('ordinary user, actual coordinator directive, and API output remain distinct presentation roles',()=>{
 assert.equal(messagePresentation('user'),'message human');
 assert.equal(messagePresentation('coordinator_input'),'message agent task-instruction');
 assert.equal(messagePresentation('api_result'),'message api-result');
 assert.equal(messagePresentation('tool'),'message api-result');
});
test('observed cumulative header never replaces missing usage with zeros or latest-turn totals',async()=>{
 const {observedUsageLabels}=await import('../dist/research-view.js');assert.deepEqual(observedUsageLabels(undefined).values,[]);
 const observed={coverage:'observed_only',startedAttempts:3,recordedAttempts:2,archivedPhysicalStarts:5,linkedPhysicalTurns:3,providerTurns:1,observedCallTurns:2,unreportedTurns:0,inputTotal:2345,write:0,cacheHitPercent:12.5};
 const x=observedUsageLabels(observed);assert.deepEqual(x.values,['输入 2.35k','输出 0.00','缓存 12.50%']);assert.match(x.coverage,/3 \/ 归档开始 5/);assert(!x.values.join('').includes('*'));
 assert.deepEqual(observedUsageLabels({...observed,inputTotal:undefined,read:2210,write:undefined,cacheHitPercent:undefined}).values,['读取 2.21k']);
});
test('only replay-proven permanent title wins; authored title and legacy/fresh overview are independent',async()=>{
 const {taskDisplayTitle,validPermanentTaskTitle}=await import('../dist/contracts.js');
 assert.equal(taskDisplayTitle('Extract evidence','提取证据'),'提取证据');
 assert.equal(taskDisplayTitle('Extract evidence','𐀀'.repeat(16)),'𐀀'.repeat(16));
 for(const bad of [{title:'旧记录标题',legacyText:true},{title:'Fresh but not a permanent receipt',legacyText:false},'研'.repeat(17),' 证据','证据 ','证\u0085据','证\u0000据','\ud800','']){assert(!validPermanentTaskTitle(bad));assert.equal(taskDisplayTitle('Extract evidence',bad),'Extract evidence')}
 assert.equal(taskDisplayTitle('Extract evidence',undefined),'Extract evidence');
});

test('archive state only reports exact missing/unavailable without creating message',async()=>{const {recordedHistoryAvailabilityLabel}=await import('../dist/research-view.js');assert.equal(recordedHistoryAvailabilityLabel(undefined),undefined);assert.equal(recordedHistoryAvailabilityLabel('available'),undefined);assert.equal(recordedHistoryAvailabilityLabel('missing'),'记录缺失');assert.equal(recordedHistoryAvailabilityLabel('unavailable'),'记录不可用')});
