import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {projectSidebarTaskRows,researchSidebarRenderKey,sidebarSectionSplit,sidebarVisualDepth,sidebarMeasuredWidth,sidebarWidthRange} from '../dist/sidebar-tree.js';

const rows=[
 {id:'a',title:'Researcher'},
 {id:'b',parentId:'a',title:'Executor'},
 {id:'c',parentId:'b',title:'Verifier'},
 {id:'d',parentId:'a',title:'Writer'},
 {id:'e',title:'Independent root'},
];
const ids=projected=>projected.map(r=>r.task.id);
test('sidebar preserves actual task identities, sibling order and factual parent depth',()=>{
 const tree=projectSidebarTaskRows(rows,new Set());
 assert.deepEqual(ids(tree),['a','b','c','d','e']);
 assert.deepEqual(tree.map(r=>r.depth),[0,1,2,1,0]);
 assert.deepEqual(tree.map(r=>[r.hasChildren,r.expanded]),[[true,true],[true,true],[false,false],[false,false],[false,false]]);
 assert.equal(tree[2].task,rows[2],'render the original actual row, never a fake identity');
 assert.deepEqual(rows.map(r=>r.id),['a','b','c','d','e']);
});
test('collapsed branch cannot reappear through orphan fallback or hide unrelated siblings',()=>{
 const tree=projectSidebarTaskRows(rows,new Set(['b']));
 assert.deepEqual(ids(tree),['a','b','d','e']);assert.equal(tree[1].expanded,false);
 assert.deepEqual(ids(projectSidebarTaskRows(rows,new Set(['a']))),['a','e']);
 assert.deepEqual(ids(projectSidebarTaskRows(rows,new Set(['unloaded']))),['a','b','c','d','e']);
});
test('missing parents, self links and cycles remain bounded without invented rows',()=>{
 const malformed=[{id:'x',parentId:'absent'},{id:'y',parentId:'y'},{id:'a',parentId:'b'},{id:'b',parentId:'a'}];
 const tree=projectSidebarTaskRows(malformed,new Set());
 assert.deepEqual(ids(tree),['x','y','a','b']);assert.equal(new Set(ids(tree)).size,malformed.length);
 assert.deepEqual(ids(projectSidebarTaskRows(malformed,new Set(['a']))),['x','y','a']);
 assert.deepEqual(projectSidebarTaskRows([],new Set()),[]);
 const deep=Array.from({length:256},(_,i)=>({id:String(i),...(i?{parentId:String(i-1)}:{})}));
 const projected=projectSidebarTaskRows(deep,new Set());assert.equal(projected.length,256);assert.equal(projected.at(-1).depth,255);
 assert.equal(sidebarVisualDepth(projected.at(-1).depth+1),6);
 assert.deepEqual([-1,0,1,6,7].map(sidebarVisualDepth),[0,0,1,6,6]);
});

test('section splitter bounds actual viewport and restores requested share on resize',()=>{
 assert.deepEqual(sidebarSectionSplit(400,.5),{fraction:.5,min:.18,max:.82});
 assert.equal(sidebarSectionSplit(400,-1).fraction,.18);
 assert.equal(sidebarSectionSplit(400,2).fraction,.82);
 assert.equal(sidebarSectionSplit(400,NaN).fraction,.5);
 assert.equal(sidebarSectionSplit(100,.8).fraction,.5);
 assert.equal(sidebarSectionSplit(0,.2).fraction,.5);
 assert.equal(sidebarSectionSplit(Infinity,.2).fraction,.5);
 assert.equal(sidebarSectionSplit(800,.8).fraction,.8);
});

test('one measured width range prevents narrow right drag reversing and retains the wide preference',()=>{
 assert.deepEqual(sidebarWidthRange(450),{min:96,max:157});
 assert.equal(sidebarMeasuredWidth(450,228),157);
 assert.equal(sidebarMeasuredWidth(450,157+36),157);
 assert.equal(sidebarMeasuredWidth(450,96+36),132);
 assert.equal(sidebarMeasuredWidth(450,132-16),116);
 assert.equal(sidebarMeasuredWidth(1280,228),228);
 assert.deepEqual(sidebarWidthRange(1280),{min:144,max:420});
 assert.equal(sidebarMeasuredWidth(180,144),63);
});
test('sidebar key uses visible exact identities, not unrelated poll observations',()=>{
 const p={id:'p',generation:'2',name:'Project'};
 const task={id:'t',title:'Original',permanentTitle:'Displayed',parentId:'parent',status:'running',todoCounts:{done:0,total:2},actualAgent:{role:'executor'}};
 const state={locale:'zh-CN',caps:{researchProgress:true,independentChatRead:true},page:{projects:[p],hasMore:false},project:p,progress:{taskCounts:{done:0,total:1},canSelectTask:true,tasks:[task]},expanded:true,collapsed:new Set(),coordinatorSelected:false,chatPage:{chats:[{id:'c',title:'Chat',revision:'1'}],hasMore:false}};
 const key=researchSidebarRenderKey(state);
 assert.equal(researchSidebarRenderKey({...state,progress:{...state.progress,tasks:[{...task,taskRevision:'99',latestTurn:{durationMs:17}}]}}),key);
 assert.notEqual(researchSidebarRenderKey({...state,project:{...p,generation:'3'}}),key);
 assert.notEqual(researchSidebarRenderKey({...state,progress:{...state.progress,canSelectTask:false}}),key);
 assert.notEqual(researchSidebarRenderKey({...state,progress:{...state.progress,tasks:[{...task,status:'completed'}]}}),key);
 assert.notEqual(researchSidebarRenderKey({...state,progress:{...state.progress,tasks:[{...task,parentId:'other'}]}}),key);
 assert.notEqual(researchSidebarRenderKey({...state,collapsed:new Set(['t'])}),key);
 assert.notEqual(researchSidebarRenderKey({...state,chatPage:{...state.chatPage,chats:[{...state.chatPage.chats[0],revision:'2'}]}}),key);
});

test('tree focus removes rectangular outlines without changing selected fill or caret hover',async()=>{
 const css=await readFile(new URL('../dist/browser.css',import.meta.url),'utf8');
 for(const selector of ['.browser-sidebar .browser-tree-section-toggle','.browser-sidebar .browser-tree-row','.browser-sidebar .browser-all-library','.browser-sidebar .browser-chat-row']){
  const rule=css.split('}').find(r=>r.includes(selector+':focus-visible')&&r.includes('outline:none'));
  assert(rule,selector);
  assert.match(rule,/outline:none/);
 }
 assert.match(css,/\.browser-tree-node>\.browser-tree-toggle:focus-visible\{outline:none;box-shadow:inset 0 -1px var\(--muted\)\}/);
 assert.match(css,/\.browser-tree-node\.selected,\.browser-sidebar \.browser-tree-row\.selected,\.browser-sidebar \.browser-all-library\.selected\{background:var\(--selected\)\}/);
 assert.match(css,/\.browser-sidebar \.browser-tree-row:focus-visible \.browser-row-title/);assert.match(css,/text-decoration:underline;text-underline-offset:2px/);
});
