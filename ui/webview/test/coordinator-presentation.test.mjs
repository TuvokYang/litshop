import {test} from 'node:test';import assert from 'node:assert/strict';import {decodeCoordinatorSnapshot} from '../dist/coordinator-presentation.js';
const projectId='10000000-0000-4000-8000-000000000001',conversationId='10000000-0000-4000-8000-000000000002',childTaskId='10000000-0000-4000-8000-000000000003',todoId='10000000-0000-4000-8000-000000000004';
test('exact main identity is independent from project and child, legacy means absent',()=>{
 const scope={projectId,generation:'3',viewRevision:19};
 assert.deepEqual(decodeCoordinatorSnapshot(scope),scope);
 const main={conversationId,revision:'19',phase:'closed',name:'实际角色',title:'总协调',summary:'真实摘要',todoCounts:{done:1,total:1},todos:[{id:todoId,title:'核验',status:'done',endMs:100}],delegations:[{childTaskId,sourceConversationId:conversationId,sequence:'8',createdMs:20,targetRole:'executor'}],hasMoreDelegations:false};
 const result=decodeCoordinatorSnapshot({...scope,main});assert.equal(result.main.conversationId,conversationId);assert.equal(result.main.todoCounts.done,1);assert.equal(result.main.delegations[0].childTaskId,childTaskId);
 for(const change of [{conversationId:projectId},{title:'过'.repeat(17)},{todoCounts:{done:0,total:1}},{todos:[]},{delegations:[{...main.delegations[0],sourceConversationId:projectId}]},{delegations:[{...main.delegations[0],targetRole:'coordinator'}]},{delegations:[main.delegations[0],main.delegations[0]]},{rawPrompt:'private'}])assert.equal(decodeCoordinatorSnapshot({...scope,main:{...main,...change}}),undefined);
});
import {projectBoardProjection} from '../dist/research-board-shell.js';
import {boardCoordinatorPresentation} from '../dist/research-board-graph.js';
import {layoutTopologyForViewport} from '../dist/topology-layout.js';
test('actual independent main becomes a distinct graph node; only durable delegation creates its edge',()=>{
 const project={id:projectId,generation:'3',name:'研究'},child={id:childTaskId,title:'真实子任务',status:'pending',todoCounts:{done:0,total:0}};
 const snapshot={projectId,taskId:projectId,revision:19,progress:{selection:'project',tasks:[child],canSelectTask:true}};
 const scope={projectId,generation:'3',viewRevision:19};
 assert.equal(projectBoardProjection(project,snapshot,scope).nodes.length,1);
 const main={conversationId,revision:'19',phase:'closed',name:'协调者',title:'实际主任务',summary:'实际摘要',todoCounts:{done:1,total:1},todos:[{id:todoId,title:'核验',status:'done'}],delegations:[{childTaskId,sourceConversationId:conversationId,sequence:'8',createdMs:20,targetRole:'executor'}],hasMoreDelegations:false};
 const actual=decodeCoordinatorSnapshot({...scope,main});assert(actual);
 const board=projectBoardProjection(project,snapshot,actual);assert.equal(board.nodes.length,2);assert.equal(board.nodes[0].task,undefined);assert.equal(board.nodes[0].coordinator.conversationId,conversationId);assert.equal(board.nodes[0].title,'实际主任务');assert.equal(board.edges.length,1);assert.equal(board.edges[0].kind,'delegation');
 const graph=layoutTopologyForViewport({nodes:board.nodes.map((n,order)=>({id:n.id,width:256,height:176,order})),edges:board.edges,coordinatorId:board.coordinatorId},{width:798,height:533});assert.equal(graph.edges.length,1);assert(graph.edges[0].routed);assert.equal(graph.nodes.find(n=>n.id===board.coordinatorId).rank,-1);
 const card=boardCoordinatorPresentation(main,'zh-CN');assert.equal(card.todoCount,'1/1');assert.equal(card.status,'已关闭');assert.equal(card.summary,'实际摘要');
 const noProof=projectBoardProjection(project,snapshot,decodeCoordinatorSnapshot({...scope,main:{...main,delegations:[]}}));assert.equal(noProof.nodes.length,2);assert.equal(noProof.edges.length,0);
 assert.equal(projectBoardProjection(project,{...snapshot,revision:20},actual).coordinatorId,undefined);
});

test('two distinct researcher delegations survive exact main role checks and board edges',()=>{
 const childB='10000000-0000-4000-8000-000000000005';
 const project={id:projectId,generation:'3',name:'研究'};
 const scope={projectId,generation:'3',viewRevision:20};
 const main={conversationId,revision:'20',phase:'active',name:'协调者',todoCounts:{done:0,total:0},todos:[],
   delegations:[{childTaskId,sourceConversationId:conversationId,sequence:'8',createdMs:20,targetRole:'researcher'},
                {childTaskId:childB,sourceConversationId:conversationId,sequence:'9',createdMs:21,targetRole:'researcher'}],hasMoreDelegations:false};
 const actual=decodeCoordinatorSnapshot({...scope,main});assert(actual);
 const tasks=[childTaskId,childB].map(id=>({id,title:'检索证据',status:'running',todoCounts:{done:0,total:1},actualAgent:{name:'研究器',role:'researcher'}}));
 const snapshot={projectId,taskId:projectId,revision:20,progress:{selection:'project',tasks,canSelectTask:true}};
 const board=projectBoardProjection(project,snapshot,actual);
 assert.equal(board.nodes.length,3);assert.equal(board.edges.filter(e=>e.kind==='delegation').length,2);
 assert.deepEqual(new Set(board.edges.map(e=>e.to)),new Set(['task:'+childTaskId,'task:'+childB]));
 for(const bad of ['custom','translator','assistant','unknown','coordinator'])assert.equal(decodeCoordinatorSnapshot({...scope,main:{...main,delegations:[{...main.delegations[0],targetRole:bad}]}}),undefined);
 assert.equal(decodeCoordinatorSnapshot({...scope,main:{...main,delegations:[main.delegations[0],{...main.delegations[1],childTaskId}]}}),undefined);
});
