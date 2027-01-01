import test from 'node:test';
import assert from 'node:assert/strict';
import {projectSidebarTaskRows,sidebarSectionSplit,sidebarVisualDepth} from '../dist/sidebar-tree.js';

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
