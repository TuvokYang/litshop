import test from 'node:test';import assert from 'node:assert/strict';
import {decodeHostMessage} from '../dist/contracts.js';
import {graphRevisionLabel} from '../dist/research-graph-records.js';
const p='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',t='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const task={id:t,title:'实验执行',status:'pending',taskRevision:'6',todoCounts:{done:0,total:1},graphPin:{projectGeneration:'3',graphRevision:'2'},actualAgent:{name:'执行器',role:'executor',graphRevision:'1'}};
const control={savedRevision:'7',savedGeneration:'3',savedGrant:true,topology:true,taskRules:false,roleTemplate:false,maxPins:4,childRoles:['executor','researcher'],pendingProposals:[{sequence:'8',sourceTurn:'4',baseRevision:'2',editCount:2,pinCount:1}]};
const s={projectId:p,taskId:p,revision:8,taskTitle:'研究',status:'pending',progress:{selection:'project',projectTitle:'研究',projectGeneration:'3',taskCounts:{done:0,total:1},todoCounts:{done:0,total:1},transcriptAvailable:false,tasks:[task],graphControl:control},todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[]};
const decode=snapshot=>decodeHostMessage({version:1,type:'research.snapshot',snapshot});
test('actual saved graph metadata is bounded, scoped, never a live grant or prompt payload',()=>{
 assert.ok(decode(s));assert.equal(graphRevisionLabel(task.graphPin,task.actualAgent.graphRevision,'3'),'固定 v2 / 实际 v1');assert.equal(graphRevisionLabel(task.graphPin,undefined,'4'),'旧代固定 v2');
 const edit=(graphControl,tasks=[task])=>({...s,progress:{...s.progress,graphControl,tasks}});
 for(const bad of [{...control,active:true},{...control,savedGeneration:'4'},{...control,savedRevision:'9'},{...control,childRoles:['coordinator']},{...control,pendingProposals:[{...control.pendingProposals[0],sequence:'9'}]},{...control,pendingProposals:[{...control.pendingProposals[0],taskRules:['private']}]}])assert.equal(decode(edit(bad)),undefined);
 assert.equal(decode(edit(control,[{...task,graphPin:{projectGeneration:'5',graphRevision:'2'}}])),undefined);
 assert.equal(decode(edit(control,[{...task,actualAgent:{...task.actualAgent,graphRevision:'0'}}])),undefined);
 assert.equal(decode({...s,progress:{...s.progress,graphPin:task.graphPin}}),undefined);
});
