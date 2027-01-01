import test from 'node:test';import assert from 'node:assert/strict';
import {layoutTopologyForViewport,topologyFitScale,inspectRenderedTopology,routeTopologyEdge} from '../dist/topology-layout.js';
// Exact identities/delegation sequences from the marked actual local ACP
// five-child synthetic fixture; no dependency, title or actor is inferred.
const actualRoot='coordinator:b0e28a55-af1c-4c4a-a7cc-ced4005eca1e';
const actualTaskIds=['8c5546fc-84fc-40e8-a58e-c91680d35f06','f89e7146-1ce9-46b3-a396-3da44059c116','4537d58f-7a29-4630-b3a5-43222bfe8b42','67499f1a-ed70-4bd0-9335-813afa7310ca','ff815c32-c6bb-4374-a4b6-0ae155b05b44'];
const actualDependencies=[[],[0],[1],[1],[2,3]];
function graph(root,ids,deps){const nodes=[root,...ids.map(x=>'task:'+x)].map((id,order)=>({id,order,width:256,height:176})),edges=ids.flatMap((id,i)=>[...deps[i].map(from=>({id:'dep:'+ids[from]+':'+id,from:'task:'+ids[from],to:'task:'+id,kind:'dependency'})),{id:'delegate:'+(8+i)+':'+id,from:root,to:'task:'+id,kind:'delegation'}]);return {nodes,edges,coordinatorId:root}}
const actual=()=>graph(actualRoot,actualTaskIds,actualDependencies);
function renderedClear(layout){
 const ids=new Set(layout.nodes.map(n=>n.id));assert.equal(ids.size,layout.nodes.length);
 for(let i=0;i<layout.nodes.length;i++){const a=layout.nodes[i];assert(a.x>=0&&a.y>=0&&a.x+a.width<=layout.width+1e-7&&a.y+a.height<=layout.height+1e-7);for(let j=i+1;j<layout.nodes.length;j++){const b=layout.nodes[j];assert(a.x+a.width<=b.x||b.x+b.width<=a.x||a.y+a.height<=b.y||b.y+b.height<=a.y,'physical cards overlap')}}
 for(const e of layout.edges){if(!e.routed)continue;const values=e.path.match(/[MC]|-?\d+(?:\.\d+)?/g);assert(values&&values[0]==='M');let a={x:Number(values[1]),y:Number(values[2])};for(let j=3;j<values.length;j+=7){assert.equal(values[j],'C');const b={x:Number(values[j+1]),y:Number(values[j+2])},c={x:Number(values[j+3]),y:Number(values[j+4])},d={x:Number(values[j+5]),y:Number(values[j+6])};for(let k=0;k<=120;k++){const t=k/120,u=1-t,x=u*u*u*a.x+3*u*u*t*b.x+3*u*t*t*c.x+t*t*t*d.x,y=u*u*u*a.y+3*u*u*t*b.y+3*u*t*t*c.y+t*t*t*d.y;for(const n of layout.nodes)if(n.id!==e.from&&n.id!==e.to)assert(!(x>n.x+1e-7&&x<n.x+n.width-1e-7&&y>n.y+1e-7&&y<n.y+n.height-1e-7),'rendered curve intersects non-endpoint card');}a=d;}}
 const q=inspectRenderedTopology(layout.edges);assert.deepEqual(q.overlapping,[]);assert.deepEqual(q.abruptTails,[]);assert.deepEqual(q.reversals,[]);return q;
}
test('actual five-child board fits native-size cards/fonts in 1071×729, strict geometry and reduced vertical blank',()=>{
 const input=actual(),v={width:1071,height:729},l=layoutTopologyForViewport(input,v),q=renderedClear(l),fit=topologyFitScale(v,l);assert.equal(l.nodes.length,6);assert.equal(l.edges.length,10);assert.equal(l.diagnostics.unroutedEdges.length,0);assert.equal(q.unverified.length,0);assert.equal(fit,1);assert.equal(l.width,1016);assert.equal(l.height,700);assert(l.grid.pitchX<l.grid.cellWidth);assert.equal(l.grid.rows,3);assert.equal(l.nodes[0].id,actualRoot);assert(l.nodes.slice(1).every(n=>n.y>l.nodes[0].y));
 assert(l.nodes.every(n=>n.width===256&&n.height===176));assert((v.height-l.height*fit)/2+l.nodes[0].y*fit<40);assert(q.crossings<=3);assert(Math.max(...Object.values(q.pathShape).map(s=>s.maxTurn))<55);assert(Math.max(...Object.values(q.pathShape).map(s=>s.maxTight))<36);for(const edge of l.edges.filter(e=>e.kind==='dependency')){const a=l.nodes.find(n=>n.id===edge.from),b=l.nodes.find(n=>n.id===edge.to);assert(a.rank<b.rank&&a.x<b.x,'logical rank progression still left-to-right');}
 assert(l.diagnostics.searchStates<6000);assert.deepEqual(layoutTopologyForViewport(input,v),l);
});
test('initial larger graph and settled smaller graph retain same safe topology; narrow/height-limited board preserves existing fallback',()=>{
 const input=actual(),initial=layoutTopologyForViewport(input,{width:1071,height:873}),settled=layoutTopologyForViewport(input,{width:1071,height:729});assert.deepEqual(initial.nodes,settled.nodes);assert.deepEqual(initial.edges,settled.edges);for(const v of [{width:798,height:533},{width:980,height:700},{width:1071,height:440},{width:1370,height:750}]){const l=layoutTopologyForViewport(input,v);renderedClear(l);assert.equal(l.width,1220);assert.equal(l.height,432);assert(l.grid.pitchX>=l.grid.cellWidth);assert.equal(l.diagnostics.unroutedEdges.length,0);}
});
test('bounded deterministic varying DAGs retain actual IDs/edges, disjoint cards and safe emitted curves',()=>{
 let state=0x1c9e;const random=()=>{state=(Math.imul(state,1664525)+1013904223)>>>0;return state/2**32};
 for(let run=0;run<6;run++){const n=4+run%3,ids=Array.from({length:n},(_,i)=>`fixture-${run}-${i}`),deps=ids.map((_,i)=>i?[Math.floor(random()*i)]:[]),input=graph('coordinator:random-'+run,ids,deps),before=JSON.stringify(input),v={width:run%2?1071:798,height:run%2?729:533},l=layoutTopologyForViewport(input,v),q=renderedClear(l);assert.equal(JSON.stringify(input),before);assert.deepEqual(new Set(l.nodes.map(n=>n.id)),new Set(input.nodes.map(n=>n.id)));assert.deepEqual(new Set(l.edges.map(e=>e.id)),new Set(input.edges.map(e=>e.id)));assert(l.diagnostics.searchStates<=l.options.maxTotalSearchStates);if(l.grid&&l.grid.pitchX<l.grid.cellWidth){assert.equal(q.unverified.length,0);assert(l.nodes.every(n=>n.width===256&&n.height===176));assert(l.nodes.slice(1).every(n=>n.y>l.nodes[0].y));}}
});

 test('transient communication routing over the optimized actual structural board preserves safe paths',()=>{
 const input=actual(),l=layoutTopologyForViewport(input,{width:1071,height:729}),routes=[...l.edges];
 // Geometric regression only: these are proposed local test edge directions,
 // never claimed as actual or delivered communication receipts.
 for(const [id,from,to] of [['a',actualRoot,input.nodes[1].id],['b',input.nodes[1].id,input.nodes[2].id],['c',input.nodes[2].id,actualRoot]]){const r=routeTopologyEdge(l,{id:'geometry-communication-'+id,from,to,kind:'communication'},routes);assert(r.routed);routes.push(r)}
 const q=renderedClear({...l,edges:routes});assert.equal(q.unverified.length,0);assert.equal(routes.length,13);
 });

test('second actual controlled runtime five-child UUID set uses the same non-hardcoded safe placement',()=>{
 const ids=['a9da1a2f-cf83-4b5a-a3e8-f735e0a00a0c','91f60084-58c8-4fef-8d0f-b7b041fb52dd','be1286d9-f9b5-4baa-bd50-719523dbee0c','7a8d501a-ddf9-4efb-80c5-d1e869b079a9','0586235a-71ee-479f-a7f5-448d4626f4e7'];
 const input=graph('coordinator:73823e07-bfe2-4fb9-bebe-c9e6ff38befc',ids,actualDependencies),viewport={width:1071,height:729},l=layoutTopologyForViewport(input,viewport),q=renderedClear(l);assert.equal(l.width,1016);assert.equal(l.height,700);assert.equal(topologyFitScale(viewport,l),1);assert.equal(l.diagnostics.unroutedEdges.length,0);assert.equal(q.unverified.length,0);assert(q.crossings<=3);assert(Math.max(...Object.values(q.pathShape).map(s=>s.maxTurn))<55);
});
