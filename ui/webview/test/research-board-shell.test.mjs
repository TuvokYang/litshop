import test from 'node:test';import assert from 'node:assert/strict';import {readFile} from 'node:fs/promises';
import {projectBoardProjection,researchBoardReservation,researchBoardReservationFrame} from '../dist/research-board-shell.js';import {layoutTopologyForViewport,topologyFitScale} from '../dist/topology-layout.js';import {BrowserReadHost} from '../dist/browser-host.js';
const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),project={id:id(1),name:'Typed test project',generation:'3'},A=id(2),B=id(3),C=id(4),D=id(5);
// Explicit unit fixture only, never a production or browser preview data source.
const rows=[{id:A,title:'A',status:'completed',todoCounts:{done:1,total:1}},{id:B,title:'B',status:'pending',todoCounts:{done:0,total:0},parentId:A,dependencies:[A]},{id:C,title:'C',status:'running',todoCounts:{done:0,total:1},parentId:B},{id:D,title:'D',status:'pending',todoCounts:{done:0,total:0},dependencies:[C,id(99)]}];
const snapshot={projectId:project.id,taskId:project.id,revision:8,taskTitle:project.name,status:'pending',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],progress:{selection:'project',projectTitle:project.name,taskCounts:{done:1,total:4},todoCounts:{done:1,total:2},transcriptAvailable:false,canSelectTask:true,tasks:rows}};
test('real BrowserReadHost-decoded project state projects only declared dependencies, no Coordinator or parent/blocked inference',async()=>{
 const host=new BrowserReadHost(async(url,options)=>{assert.equal(url,'/api/preview/research/select');assert.deepEqual(JSON.parse(options.body),{projectId:project.id,generation:'3'});return Response.json({version:1,type:'research.snapshot',snapshot})});const scoped=await host.selectProject(project),graph=projectBoardProjection(project,scoped);assert(graph);assert.equal(graph.revision,8);assert.equal(graph.generation,'3');assert.equal(graph.nodes.length,4);assert.equal(graph.partial,true);assert(graph.nodes.every(n=>n.id.startsWith('task:')));assert.deepEqual(graph.edges.map(x=>[x.from,x.to]),[['task:'+A,'task:'+B],['task:'+C,'task:'+D]]);assert.equal(graph.nodes[0].task.actualAgent,undefined);assert.equal(graph.nodes[0].task.latestTurn,undefined);assert.equal(projectBoardProjection(project,{...scoped,taskId:B}),undefined);assert.equal(projectBoardProjection({...project,id:id(9)},scoped),undefined);assert.equal(projectBoardProjection(project,{...scoped,progress:{...scoped.progress,tasks:undefined}}),undefined);
 const layout=layoutTopologyForViewport({nodes:graph.nodes.map((n,order)=>({id:n.id,width:256,height:176,order})),edges:graph.edges},{width:798,height:533});assert.equal(layout.nodes.length,4);assert(layout.edges.some(e=>e.routed));assert.equal(layout.coordinatorId,undefined);const before=JSON.stringify(layout);const reservation=researchBoardReservation(700,34,true);assert(topologyFitScale({width:798,height:reservation.graphHeight},layout)>0);assert.equal(JSON.stringify(layout),before,'graph compression must not mutate topology');
});
test('reserve empty track before actual FIFO, max20% including gap, smooth forward only; no source means no track',()=>{
 assert.deepEqual(researchBoardReservation(600,40,false),{available:560,graphHeight:560,trackHeight:0,bottomGap:0});
 for(const h of [0,10,35,80,161,533,700,1000]){const r=researchBoardReservation(h,34,true);assert(r.trackHeight<=r.available*.2);assert(r.bottomGap<=r.trackHeight);assert.equal(r.graphHeight+r.trackHeight,r.available);let previous=-1;for(let i=0;i<=100;i++){const x=researchBoardReservationFrame(0,r.trackHeight,i/100);assert(x>=previous&&x<=r.trackHeight+.001);previous=x;}assert.equal(previous,r.trackHeight)}
});
test('browser production selects verified project board and leaves absent journal track hidden',async()=>{
 const js=await readFile(new URL('../dist/browser.js',import.meta.url),'utf8'),shell=await readFile(new URL('../dist/research-board-shell.js',import.meta.url),'utf8'),css=await readFile(new URL('../dist/browser.css',import.meta.url),'utf8');assert(js.includes('projectBoardProjection(project, snapshot, this.coordinatorSnapshot)')&&js.includes('new ResearchBoardShell(this.content, board, mount, track')&&js.includes('this.caps?.researchProgressEvents === true')&&js.includes('this.selectTask(p, id)')&&js.includes('this.selectCoordinator(p)'));assert(shell.includes('this.track.hidden = true')&&shell.includes("'data-board-reservation', 'compress'")&&shell.includes('await this.reserve(signal)'));assert(css.includes('max-width:1200px')&&css.includes('max-width:780px')&&css.includes('contain:paint;isolation:isolate'));
});

test('real decoded project view shows permanent title in board/history while new pending attempt has no overview',async()=>{
 const {boardHistoryRows}=await import('../dist/research-task-history.js');
 const {boardCardPresentation}=await import('../dist/research-board-graph.js');
 const named={...rows[0],status:'pending',taskRevision:'7',title:'Authored instruction',permanentTitle:'固定提取证据'};
 const view={...snapshot,progress:{...snapshot.progress,projectGeneration:'3',tasks:[named,...rows.slice(1)]}};
 const host=new BrowserReadHost(async()=>Response.json({version:1,type:'research.snapshot',snapshot:view}));
 const decoded=await host.selectProject(project),graph=projectBoardProjection(project,decoded);assert(graph);
 const node=graph.nodes.find(n=>n.task?.id===A);assert(node);assert.equal(node.title,'固定提取证据');assert.equal(node.task.title,'Authored instruction');
 assert.equal(boardHistoryRows(graph.nodes).find(r=>r.id===A).title,'固定提取证据');
 const card=boardCardPresentation(node.task,graph,'zh-CN');assert.equal(card.summary,undefined);assert(card.tooltip.some(x=>x.includes('Authored instruction')));
});
