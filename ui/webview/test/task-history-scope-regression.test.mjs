/** Independent RPC79 UI contract tests. Deliberate synthetic receipt values,
 * no production data or inferred author/agent. */
import test from 'node:test';import assert from 'node:assert/strict';
import {decodeTaskHistory,decodeCoordinatorHistory} from '../dist/coordinator-history-presentation.js';
import {ResearchView} from '../dist/research-view.js';
import {decodeHostMessage} from '../dist/contracts.js';
import {boardCoordinatorPresentation} from '../dist/research-board-graph.js';
const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0');
const projectId=id(1),taskId=id(2),attemptId=id(3),previousId=id(4),mainId=id(5);
const task={projectId,generation:'3',viewRevision:18,taskId,attemptId,claimRevision:'11',availability:'available',totalTurns:1,hasMore:false,turns:[{index:0,startedMs:100,endedMs:120,outcome:'completed',profileName:'Actual child',userText:'User wording does not establish author identity.',assistantText:'Actual result',metrics:{observedModelCalls:1}}]};
test('child history terminal-only with bounded exact distinct identities; main may have incomplete visible turn',()=>{
 assert.deepEqual(decodeTaskHistory(task),task);
 const pending={index:0,startedMs:100,profileName:'Actual child',userText:'visible retained instruction'};
 const bad=[{...task,turns:[pending]},{...task,projectId:attemptId},{...task,taskId:attemptId},{...task,totalTurns:1025,hasMore:true},{...task,totalTurns:0,turns:[]},{...task,claimRevision:'19'},{...task,turns:[{...task.turns[0],author:'owner'}]},{...task,turns:[{...task.turns[0],sender:'Coordinator'}]},{...task,turns:[{...task.turns[0],endedMs:99}]},{...task,availability:'missing'}];
 for(const x of bad)assert.equal(decodeTaskHistory(x),undefined,JSON.stringify(x));
 assert(decodeTaskHistory({...task,availability:'missing',totalTurns:0,turns:[]}));
 const main={projectId,generation:'3',viewRevision:18,conversationId:mainId,mainRevision:'18',availability:'available',totalTurns:1,hasMore:false,turns:[pending]};assert(decodeCoordinatorHistory(main),'recorded main may have incomplete physical turn');
});
test('same-task old attempt cannot replace exact selected last-attempt transcript, nor stale view/project/generation',()=>{
 const f={snapshot:{projectId,taskId,revision:18,progress:{selection:'task',projectGeneration:'3',lastAttemptId:attemptId,attempts:[{id:previousId},{id:attemptId}]}},render(){this.rendered=(this.rendered??0)+1}};
 const apply=value=>ResearchView.prototype.applyTaskHistory.call(f,value);
 assert.equal(apply(task),true);assert.equal(f.rendered,1);const current=f.taskHistory;
 for(const bad of [{...task,attemptId:previousId},{...task,viewRevision:17},{...task,generation:'2'},{...task,projectId:id(9)},{...task,taskId:id(10)},{...task,claimRevision:'19'}]){assert.equal(apply(bad),false);assert.strictEqual(f.taskHistory,current);assert.equal(f.rendered,1)}
});
test('rendered child request is neutral task instruction; same main text direction renders owner bubble only for main',()=>{
 class Node{constructor(tag){this.tagName=tag;this.children=[];this.className='';this.attributes={};this.dataset={};this.classList={add:x=>this.className+=' '+x};}append(...nodes){this.children.push(...nodes)}setAttribute(k,v){this.attributes[k]=v}}
 const previous=globalThis.document;globalThis.document={createElement:tag=>new Node(tag)};
 try{const pane=new Node('div'),conversation=new Node('div');ResearchView.prototype.mountRecordedHistory.call({},pane,conversation,task,true);const incoming=conversation.children[0];assert.match(incoming.className,/\btask-instruction\b/);assert.doesNotMatch(incoming.className,/\bhuman\b/);assert.equal(incoming.children[0].children[0].textContent,'任务指令');assert.equal(incoming.children[0].children[1].textContent,task.turns[0].userText);assert.equal(conversation.children[1].className,'message api-result api-call-card');
 const mainPane=new Node('div'),mainConversation=new Node('div');ResearchView.prototype.mountRecordedHistory.call({},mainPane,mainConversation,{...task,conversationId:mainId},false);assert.equal(mainConversation.children[0].className,'message human');assert.equal(mainConversation.children[0].children[0].children[0].textContent,task.turns[0].userText);
 }finally{if(previous===undefined)delete globalThis.document;else globalThis.document=previous}
});
test('closed Coordinator with complete own checklist does not imply completed research; pending remains honest',()=>{
 const main={conversationId:mainId,revision:'18',phase:'closed',name:'Coordinator',todoCounts:{done:1,total:1},todos:[{title:'own item',status:'done'}],delegations:[],hasMoreDelegations:false};
 const full=boardCoordinatorPresentation(main,'zh-CN');assert.equal(full.status,'已关闭');assert.equal(full.todoFraction,1);assert.equal(full.todoCount,'1/1');const pending=boardCoordinatorPresentation({...main,todoCounts:{done:1,total:2}},'zh-CN');assert.equal(pending.status,'已关闭');assert.equal(pending.todoFraction,.5);assert.equal(pending.todoCount,'1/2');
});

test('stale otherwise valid snapshot is refused before current history or coordinator scope is cleared',()=>{
 const scope={projectId,taskId,revision:18,taskTitle:'Synthetic selected task',status:'completed',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'task',projectTitle:'Synthetic project',projectGeneration:'3',taskCounts:{done:1,total:1},todoCounts:{done:0,total:0},transcriptAvailable:false}};
 const raw={version:1,type:'research.snapshot',snapshot:{...scope,revision:17}};assert(decodeHostMessage(raw),'stale input must be otherwise valid');const f={snapshot:scope,taskHistory:task,coordinatorHistory:{retained:true},offeredCoordinator:{retained:true},render(){throw Error('stale update may not render')}};assert.equal(ResearchView.prototype.applyHostMessage.call(f,raw),false);assert.strictEqual(f.taskHistory,task);assert.deepEqual(f.coordinatorHistory,{retained:true});assert.deepEqual(f.offeredCoordinator,{retained:true});
});
