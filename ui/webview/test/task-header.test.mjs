import test from 'node:test';
import assert from 'node:assert/strict';
import {ResearchView,taskReference,taskReferenceText,copyTaskReference,taskHeaderMetrics,compactHeaderUsage,TASK_REFERENCE_MIME} from '../dist/research-view.js';
const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const projectId=id(1),taskId=id(2),mainId=id(3),attemptId=id(4);
const child={projectId,taskId,taskTitle:'Original task',status:'completed',role:'executor',todos:[],progress:{selection:'task',projectGeneration:'6',taskRevision:'12',permanentTitle:'提取证据',committedSummary:{title:'提取证据',overview:'真实摘要',legacyText:false},actualAgent:{name:'Executor',role:'executor'}}};
const main={projectId,generation:'6',viewRevision:19,main:{conversationId:mainId,revision:'18',name:'Actual agent',title:'实证协调',summary:'实际规划与委派',todoCounts:{done:1,total:1},todos:[{title:'确认方案',status:'done'}]}};
const coordinator={projectId,taskId:mainId,taskTitle:main.main.title,role:'coordinator',todos:main.main.todos};
test('read-only exact structured TaskRef never contains prompt/path or makes fake Main a task',async()=>{
 const ref=taskReference({...child,taskPrompt:'PRIVATE',path:'/root/private'});
 assert.deepEqual(ref,{version:1,kind:'task',projectId,projectGeneration:'6',taskId,taskRevision:'12',title:'提取证据',role:'executor',summary:'真实摘要',status:'completed'});
 assert.equal(taskReference({...child,progress:{...child.progress,taskRevision:undefined}}),undefined);
 assert.equal(taskReference({...child,progress:{...child.progress,selection:'project'}}),undefined);
 assert.equal(taskReference({...child,taskId:projectId}),undefined);
 const m=taskReference(coordinator,main);assert.equal(m.kind,'coordinator');assert.equal(m.conversationId,mainId);assert(!('taskId'in m));
 assert.equal(taskReference({...coordinator,taskId:taskId},main),undefined);
 const text=taskReferenceText(ref);assert(text.startsWith('litshop-task-ref:v1:'));
 assert.deepEqual(JSON.parse(Buffer.from(text.split(':')[2],'base64url').toString()),ref);
 let written;await copyTaskReference(ref,{writeText:async v=>{written=v}});assert.equal(written,text);
 assert.equal(TASK_REFERENCE_MIME,'application/vnd.litshop.task-ref+json');
 await assert.rejects(copyTaskReference(ref,{writeText:async()=>{throw Error('denied')}}));
});
test('actual coordinator history statistics distinguish observed subsets and never sum missing/unknown rates',()=>{
 const history={availability:'available',totalTurns:4,hasMore:true,turns:[{startedMs:100,endedMs:125,metrics:{inputTotal:1000,read:900,write:40,observedModelCalls:1,rpm:8}},{startedMs:200,endedMs:250,metrics:{read:500,write:10,observedModelCalls:2}},{startedMs:300}]};
 const m=taskHeaderMetrics({},history);assert.match(m.coverage,/3 \/ 4/);assert(m.usage.includes('输入 1.00k'));assert(m.usage.includes('输出 50.00'));
 assert(m.metrics.some(x=>x.label==='读取'&&x.value==='1.40k'));assert(m.metrics.some(x=>x.label==='模型调用（观测）'&&x.value==='3'));assert(m.metrics.some(x=>x.label==='已读结束轮次历时'&&x.value==='75ms'));
 assert(!m.metrics.some(x=>['RPM','缓存命中率','工具调用（观测）'].includes(x.label)));
 assert.deepEqual(taskHeaderMetrics({},{availability:'unavailable',totalTurns:0,turns:[],hasMore:false}),{metrics:[],usage:[],coverage:undefined});
 const execution={coverage:'observed_only',startedAttempts:1,recordedAttempts:1,archivedPhysicalStarts:1,linkedPhysicalTurns:1,providerTurns:1,observedCallTurns:1,unreportedTurns:0,distinctObservedToolCalls:0,toolRounds:2,linkedWallMs:80,write:120};
 const cumulative=taskHeaderMetrics({progress:{execution,times:{startedMs:1000,endedMs:2000}}},history);assert(cumulative.metrics.some(x=>x.label==='工具调用（观测）'&&x.value==='0'));assert(cumulative.metrics.some(x=>x.label==='已链接历时'&&x.value==='80ms'));assert(!cumulative.metrics.some(x=>x.label==='输入'));
});
test('production shared header renderer has separate compact operation row and truthful readonly actions',()=>{
 const previous=globalThis.document;
 class N{constructor(tag){this.tagName=tag;this.children=[];this.attributes={};this.dataset={};this.style={};this.ownerDocument=globalThis.document}append(...x){this.children.push(...x)}prepend(...x){this.children.unshift(...x)}replaceChildren(...x){this.children=x}showModal(){assert.equal(this.tagName,"dialog");this.open=true}close(){this.open=false}remove(){}focus(){this.focused=true}addEventListener(){}getAttribute(k){return this.attributes[k]??null}setAttribute(k,v){this.attributes[k]=v}}
 globalThis.document={createElement:tag=>new N(tag),createElementNS:(_ns,tag)=>new N(tag),defaultView:{navigator:{clipboard:{writeText:async()=>{}}}}};
 try{const ctx=Object.create(ResearchView.prototype);ctx.headerExpanded=true;ctx.root=new N('main');ctx.iconBase=new URL('https://fixture.invalid/icons/');ctx.coordinatorHistory={availability:'available',totalTurns:1,hasMore:false,turns:[{startedMs:1,endedMs:10,metrics:{write:40,observedModelCalls:1}}]};ctx.render=()=>{};
 const {head}=ctx.taskHeader(coordinator,main.main.todoCounts,main.main.summary,main);
 const toolbar=head.children[0],title=head.children.find(x=>x.className==='task-title'),summary=head.children.find(x=>x.className==='summary-overview'),disclosure=head.children.find(x=>x.className==='task-progress-disclosure');
 assert.equal(toolbar.className,'task-header-tools');assert.deepEqual(toolbar.children.slice(0,4).map(x=>x.children[0].src.split('/').at(-1)),['chevron-down.svg','copy.svg','refresh.svg','trash.svg']);
 assert.equal(toolbar.children[1].disabled,false);assert.equal(toolbar.children[2].disabled,true);assert.equal(toolbar.children[3].disabled,true);
 const stats=toolbar.children.at(-1);assert.notEqual(stats.disabled,true);assert.equal(stats.children[0].src.split('/').at(-1),'chart.svg');
 assert.equal(title.children[0].src.split('/').at(-1),'agent-coordinator.svg');assert.equal(title.children[1].textContent,'实证协调');assert.equal(summary.textContent,'实际规划与委派');assert.equal(disclosure.children[0].attributes['aria-expanded'],'false');
 ctx.root.querySelector=()=>stats;
 assert.equal(stats.attributes['aria-haspopup'],'dialog');stats.onclick();const dialog=ctx.root.children[0];assert.equal(dialog.className,'api-statistics');assert.equal(dialog.tagName,'dialog');assert.equal(dialog.open,true);assert.equal(dialog.attributes['aria-modal'],'true');assert.equal(stats.attributes['aria-expanded'],'true');assert(!head.children.includes(dialog));
 stats.onclick();assert.equal(ctx.root.children.length,1);
 ctx.closeStatistics(true);assert.equal(dialog.open,false);assert.equal(stats.attributes['aria-expanded'],'false');assert.equal(stats.focused,true);
 ctx.headerExpanded=false;const collapsed=ctx.taskHeader(coordinator,main.main.todoCounts,main.main.summary,main).head;assert(!collapsed.children.some(x=>x.className==='summary-overview'));assert(collapsed.children.some(x=>x.className==='task-title'));assert(collapsed.children.some(x=>x.className==='task-progress-disclosure'));
 const empty=ctx.taskHeader({...child,progress:{selection:'project'}}).head.children[0];assert.equal(empty.children[1].disabled,true);assert.notEqual(empty.children.at(-1).disabled,true);assert.equal(empty.children.at(-1).children[1].textContent,'输入:—  输出:—  缓存:—  RPM:—  TPM:—  金额:—');
 }finally{if(previous===undefined)delete globalThis.document;else globalThis.document=previous}
});

test('compact task title header preserves all provider fields without substituting rounds or guessing TPM',()=>{
 assert.deepEqual(compactHeaderUsage({}),['输入:—','输出:—','缓存:—','RPM:—','TPM:—','金额:—']);
 assert.deepEqual(compactHeaderUsage({stats:{read:1000,write:0,cacheHitPercent:98.3,rpm:1,averageTps:100,balance:{amount:2,currency:'USD'}}}),['输入:—','输出:0.00','缓存:98.30%','RPM:1.00','TPM:—','金额:—']);
 const e={inputTotal:710020000,write:1390000,cacheHitPercent:98.3,observedWallRpm:1};assert.deepEqual(compactHeaderUsage({progress:{execution:e}}),['输入:710.02M','输出:1.39M','缓存:98.30%','RPM:1.00','TPM:—','金额:—']);
});

test('header TPM only with full actual comparable token and measured duration; partial/unknown remain absent',()=>{
 const history={availability:'available',hasMore:false,totalTurns:1,turns:[{startedMs:1000,endedMs:2000,metrics:{inputTotal:100,write:20,elapsedMs:1000,tokenBasis:'provider_turn',observedModelCalls:1}}]};
 assert.equal(compactHeaderUsage({},history).at(-2),'TPM:7.20k');assert.equal(compactHeaderUsage({},{...history,hasMore:true}).at(-2),'TPM:—');
 assert.equal(compactHeaderUsage({},{...history,turns:[{...history.turns[0],metrics:{...history.turns[0].metrics,elapsedMs:undefined}}]}).at(-2),'TPM:—');
 assert.equal(compactHeaderUsage({},{...history,turns:[{...history.turns[0],metrics:{...history.turns[0].metrics,tokenBasis:'legacy_response_unknown_scope'}}]}).at(-2),'TPM:—');
});

 test('permanent task reference remains independent of a missing overview on retry',()=>{
 const retried={...child,status:'pending',progress:{...child.progress,taskRevision:'13',committedSummary:undefined,actualAgent:undefined}};
 const ref=taskReference(retried);assert.equal(ref.title,'提取证据');assert.equal(ref.summary,undefined);assert.equal(ref.taskRevision,'13');
 const old=taskReference({...child,progress:{...child.progress,permanentTitle:undefined}});assert.equal(old.title,'Original task');
});
