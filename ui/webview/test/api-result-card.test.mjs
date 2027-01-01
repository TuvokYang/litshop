import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {renderApiCard,recordedCardStatistics,messagePresentation,ResearchView} from '../dist/research-view.js';
import {decodeTaskHistory} from '../dist/coordinator-history-presentation.js';
const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const metrics={tokenBasis:'provider_turn',observedModelCalls:1,inputTotal:100,read:60,write:10,readCache:40,writeCache:0,cacheHitPercent:40,providerTools:{started:2,completed:1,failed:1,denied:0,unresolved:0},nativeTools:{started:1,completed:1,failed:0,denied:0,unresolved:0},toolRounds:1,toolCountsTruncated:true};
const turn={index:0,startedMs:1000,endedMs:1010,outcome:'completed',profileName:'Actual profile',userText:'Neutral task instruction',assistantText:'# Report\n\nVerified data',metrics};
const history={projectId:id(1),generation:'3',viewRevision:18,taskId:id(2),attemptId:id(3),claimRevision:'11',availability:'available',totalTurns:1,turns:[turn],hasMore:false};
class Node{constructor(tag){this.tagName=tag;this.children=[];this.className='';this.attributes={};this.dataset={};this.classList={add:x=>this.className+=' '+x};}append(...nodes){this.children.push(...nodes)}setAttribute(k,v){this.attributes[k]=v}}
const walk=n=>typeof n==='string'?[]:[n,...(n.children??[]).flatMap(walk)];
const bodyText=n=>typeof n==='string'?n:(n.textContent??'')+(n.children??[]).map(bodyText).join('');
function dom(fn){const previous=globalThis.document;globalThis.document={createElement:tag=>new Node(tag),createElementNS:(_ns,tag)=>new Node(tag)};try{return fn()}finally{if(previous===undefined)delete globalThis.document;else globalThis.document=previous}}
test('API title and right timestamps, small exact physical-turn statistics, one unchanged body and no self-invented SVG',()=>dom(()=>{
 const {card,body}=renderApiCard('assistant',turn.assistantText,turn);assert.equal(card.className,'message api-result api-call-card');
 assert.equal(card.dataset.kind,'assistant');const [head,content]=card.children;assert.strictEqual(content,body);assert.equal(head.className,'api-card-header');
 const [heading,stats]=head.children;assert.equal(heading.children[0].textContent,'API 回复');assert.equal(heading.children[1].className,'api-card-times');
 assert.match(heading.children[1].children[0].textContent,/^轮次开始 /);assert.match(heading.children[1].children[1].textContent,/^轮次结束 /);assert.equal(heading.children[1].children[0].attributes.datetime,new Date(1000).toISOString());
 assert.equal(stats.className,'api-card-statistics');assert.match(stats.textContent,/供应商工具 1\/2/);assert.match(stats.textContent,/Native 工具 1\/1/);assert.match(stats.textContent,/输入 100.00/);assert(!stats.textContent.includes('读取 '));assert.match(stats.textContent,/输出 10.00/);assert.match(stats.textContent,/写缓存 0.00/);assert.match(stats.textContent,/工具记录不完整/);
 assert(walk(body).some(n=>n.tagName==='h1'&&bodyText(n)==='Report'));assert(walk(body).some(n=>n.tagName==='p'&&bodyText(n)==='Verified data'));
 assert(!walk(head).some(n=>['img','svg'].includes(n.tagName)));
 const missing=renderApiCard('tool','Only documented output').card;assert.equal(missing.children[0].children.length,1);assert.equal(missing.children[0].children[0].children[0].textContent,'工具调用');
 assert.equal(renderApiCard('report','已报告结果').card.children[0].children[0].children[0].textContent,'报告');assert.equal(messagePresentation('assistant'),'message api-result');
}));
test('closed history DTO accepts exact source counts and rejects malformed or forged per-call details',()=>{
 assert.deepEqual(decodeTaskHistory(history),history);
 for(const bad of [{...metrics,nativeTools:{...metrics.nativeTools,started:-1}},{...metrics,providerTools:{...metrics.providerTools,toolName:'complete'}},{...metrics,toolRounds:1.5},{...metrics,tokenBasis:'invented'}, {...metrics,toolCountsTruncated:1}]){
  assert.equal(decodeTaskHistory({...history,turns:[{...turn,metrics:bad}]}),undefined);
 }
 assert.deepEqual(recordedCardStatistics(undefined),[]);assert.deepEqual(recordedCardStatistics({observedModelCalls:0}),['观测模型调用 0']);
});
test('actual archive renderer emits one reply card, keeps incoming neutral child direction separate',()=>dom(()=>{
 const pane=new Node('div'),conversation=new Node('div');ResearchView.prototype.mountRecordedHistory.call(Object.create(ResearchView.prototype),pane,conversation,history,true);
 assert.equal(conversation.children.length,2);assert.match(conversation.children[0].className,/task-instruction/);assert.equal(conversation.children[1].className,'message api-result api-call-card');
 assert.match(bodyText(conversation.children[1].children[1]),/Report[\s\S]*Verified data/);
}));
test('actual complete receipt appears exactly once only with exact archived duplicate witness, commit time distinct',()=>dom(()=>{
 const completion={toolName:'complete',journalSequence:'21',committedMs:1100,outcome:'completed',report:turn.assistantText,checklist:[],dependencies:[],duplicateTurnIndex:0};
 const verified=decodeTaskHistory({...history,completion});assert(verified);
 const pane=new Node('div'),conversation=new Node('div');ResearchView.prototype.mountRecordedHistory.call(Object.create(ResearchView.prototype),pane,conversation,verified,true);
 assert.equal(conversation.children.length,2);const card=conversation.children[1];assert.equal(card.dataset.kind,'complete');assert.equal(card.children[0].children[0].children[0].textContent,'完成');assert.match(bodyText(card.children[1]),/Report[\s\S]*Verified data/);
 const timeFields=card.children[0].children[0].children[1].children.map(n=>n.textContent);assert.equal(timeFields.length,3);assert(timeFields[0].startsWith('轮次开始'));assert(timeFields[1].startsWith('轮次结束'));assert(timeFields[2].startsWith('记录时间'));
 for(const forged of [{...completion,report:'not exact'},{...completion,duplicateTurnIndex:1},{...completion,outcome:'unknown'},{...completion,dependencies:[{id:'../bad',resolved:true}]},{...completion,checklist:[{item:'x',done:false}]}])assert.equal(decodeTaskHistory({...history,completion:forged}),undefined);
 assert.equal(decodeTaskHistory({...history,turns:[{...turn,sourceTruncated:true}],completion}),undefined);
 const standalone={...completion};delete standalone.duplicateTurnIndex;const distinct=decodeTaskHistory({...history,completion:{...standalone,report:'Separate report'}});assert(distinct);
 const second=new Node('div');ResearchView.prototype.mountRecordedHistory.call(Object.create(ResearchView.prototype),new Node('div'),second,distinct,true);assert.equal(second.children.length,3);assert.equal(second.children[1].dataset.kind,'assistant');assert.equal(second.children[2].dataset.kind,'complete');
 const times=second.children[2].children[0].children[0].children[1].children;assert.equal(times.length,1);assert(times[0].textContent.startsWith('记录时间'));
 const missing=decodeTaskHistory({...history,availability:'missing',totalTurns:0,turns:[],completion:standalone});assert(missing);
 const third=new Node('div');ResearchView.prototype.mountRecordedHistory.call(Object.create(ResearchView.prototype),new Node('div'),third,missing,true);assert.equal(third.children[0].textContent,'记录缺失');assert.equal(third.children[1].dataset.kind,'complete');
}));

test('only an actual observed completion invocation shows call start and end, not turn timestamps',()=>dom(()=>{
 const completion={toolName:'complete',journalSequence:'20',committedMs:1100,outcome:'completed',report:turn.assistantText,checklist:[],dependencies:[],duplicateTurnIndex:0,actualTiming:{startedMs:1003,endedMs:1008,elapsedMs:5}};
 assert(decodeTaskHistory({...history,completion}));const {card}=renderApiCard('complete',completion.report,turn,{...completion,checklist:[{item:id(999),done:true}],dependencies:[{id:id(998),resolved:true}]});assert(!bodyText(card.children[1]).includes(id(999)));assert(!bodyText(card.children[1]).includes(id(998)));
 const fields=card.children[0].children[0].children[1].children;
 assert.deepEqual(fields.map(n=>n.textContent.split(' ')[0]),['开始','结束']);assert.equal(fields[0].attributes.datetime,new Date(1003).toISOString());assert.match(card.children[0].children[1].textContent,/调用历时 5ms/);
 assert.equal(decodeTaskHistory({...history,completion:{...completion,actualTiming:{startedMs:1008,endedMs:1003,elapsedMs:5}}}),undefined);
}));

test('actual synthetic writer report sample renders one complete card with table/math/SVG/PNG/HTML content',{skip:!process.env.LITSHOP_RICH_REPORT_FIXTURE},()=>dom(()=>{
 const source=readFileSync(process.env.LITSHOP_RICH_REPORT_FIXTURE,'utf8');
 assert.equal(createHash('sha256').update(source).digest('hex'),'d89138569eb38596fa8d08b215c3c497a07ab869ae800a68fef0ccbfe1b91118');
 const completion={toolName:'complete',journalSequence:'21',committedMs:1100,outcome:'completed',report:source,checklist:[],dependencies:[],duplicateTurnIndex:0,actualTiming:{startedMs:1003,endedMs:1013,elapsedMs:10}};
 const verified=decodeTaskHistory({...history,turns:[{...turn,assistantText:source}],completion});assert(verified);
 const conversation=new Node('div');ResearchView.prototype.mountRecordedHistory.call(Object.create(ResearchView.prototype),new Node('div'),conversation,verified,true);
 assert.equal(conversation.children.length,2);const card=conversation.children[1];assert.equal(card.dataset.kind,'complete');const nodes=walk(card.children[1]);
 for(const tag of ['table','math','svg','img','section','h3'])assert(nodes.some(n=>n.tagName===tag),tag);
 assert(!walk(card.children[0]).some(n=>n.tagName==='svg'||n.tagName==='img'));assert(!nodes.some(n=>n.className==='rich-fallback'));
}));
