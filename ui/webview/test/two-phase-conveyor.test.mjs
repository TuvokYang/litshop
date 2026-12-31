import test from 'node:test';import assert from 'node:assert/strict';
import {prepareAppend,stageAt,projectConveyor,projectLive,boardReservation,containedWidth,ConveyorRoll,applyProjection,applyVisibleProjection,RESERVE_MS,ROLL_MS} from '../dist/two-phase-conveyor.js';
const keys=n=>Array.from({length:n},(_,i)=>'receipt:'+i),metrics=(W,H)=>({planeWidth:W,planeHeight:H,contentWidth:W-10,centerOffset:0,topOffset:0});
const setup=(n,W=780,H=120)=>{const records=keys(n+1),plan=prepareAppend(records.slice(0,-1),records,records.at(-1));assert(plan);return {records,plan,H,m:metrics(W,H),plane:{left:300,top:500,width:W,height:H},source:{eventKey:plan.eventKey,card:{left:400,top:200,width:200,height:100},graph:{left:280,top:50,width:900,height:450},viewport:{left:0,top:0,width:1090,height:800}}}};
const input=s=>({records:s.records,logicalScrollTop:0,height:s.H,metrics:s.m,append:s.plan});
const frame=(s,t)=>projectLive(input(s),t,s.plane,s.source);const near=(a,b)=>Math.abs(a-b)<1e-7;
test('reject duplicate, non-tail, reordered, forged identity and oversized record admission',()=>{const a=keys(3);assert(!prepareAppend(a.slice(0,2),a,'receipt:0'));assert(!prepareAppend([a[1],a[0]],a,a[2]));assert(!prepareAppend([a[0],a[0]],[a[0],a[0],a[2]],a[2]));assert(!prepareAppend([],['x'.repeat(257)],'x'.repeat(257)));assert(prepareAppend(a.slice(0,2),a,a[2]));});
test('first graph contracts to reveal an empty complete track, final height within20% and no overlap',()=>{for(const h of [40,180,400,659,1080]){let previous=0;for(let i=0;i<=100;i++){const r=boardReservation(h,12,RESERVE_MS*i/100);assert(r.planeHeight>=previous-1e-8);previous=r.planeHeight;assert(near(r.graphHeight+r.planeHeight,h));assert(r.planeHeight<=h*.2);assert(r.empty===(i<100));}const end=boardReservation(h,12,RESERVE_MS);assert.equal(end.trackHeight,end.slots*24);}const measured=boardReservation(659,30,RESERVE_MS);assert.equal(measured.graphHeight,533);assert.equal(measured.planeHeight,126);assert.equal(boardReservation(659,0,RESERVE_MS).planeHeight,0);});
test('real drop and old row roll share one clock; vertical unfolding occurs BEFORE landing; identical final card',()=>{
 const s=setup(12),start=frame(s,0),fall=frame(s,250),unfold=frame(s,ROLL_MS*.83),end=frame(s,ROLL_MS),old=s.records.at(-2),key=s.plan.eventKey,get=(f,id)=>f.rows.find(x=>x.key===id);
 assert.equal(start.motion,'fall');assert.equal(fall.motion,'fall');assert.equal(unfold.motion,'unfold');assert.equal(end.motion,'settled');assert(get(start,old).top>get(fall,old).top&&get(fall,old).top>get(unfold,old).top);assert(!get(start,key)&&!get(fall,key)&&!get(unfold,key));assert.equal(unfold.drop.eventKey,key);assert(unfold.drop.width>8&&unfold.drop.height>8&&unfold.drop.textOpacity>0);assert(near(unfold.drop.left+unfold.drop.width/2,s.plane.left+s.plane.width/2));
 const last=frame(s,ROLL_MS-.000001).drop,final=get(end,key);assert(near(last.top-s.plane.top,final.top)&&near(last.height,final.height)&&near(last.width,final.width));assert(!end.drop);assert.deepEqual(end.rows,projectConveyor({records:s.records,height:s.H,metrics:s.m,logicalScrollTop:end.logicalScrollTop}).rows);
});
test('for every fractional frame, projected rows disjoint and sloped-side safe; unfolding confined to empty bottom slot',()=>{
 for(const W of [180,280,390,780])for(const H of [24,48,120,240])for(const n of [0,1,3,5,30]){const s=setup(n,W,H);let lastScroll=-1,lastY=-Infinity;for(let i=0;i<=160;i++){const f=frame(s,ROLL_MS*i/160);assert(f.logicalScrollTop>=lastScroll-1e-7);lastScroll=f.logicalScrollTop;for(let j=0;j<f.rows.length;j++){const r=f.rows[j];assert(r.top>=0&&r.height>0&&r.top+r.height<=H+1e-8);assert(r.width<=containedWidth(r.top,s.m)+1e-8);if(j){assert(f.rows[j-1].index<r.index);assert(near(f.rows[j-1].top+f.rows[j-1].height,r.top))}if(r.height<Math.max(r.fontSize,r.iconSize)+2)assert.equal(r.textOpacity,0)}if(f.drop){const d=f.drop;assert(!f.rows.some(r=>r.key===d.eventKey));const center=d.top+d.height/2;assert(center>=lastY-1e-8);lastY=center;if(d.phase==='unfold'){const top=d.top-s.plane.top;assert(top+1e-8>=(f.rows.at(-1)?.top??0)+(f.rows.at(-1)?.height??0));assert(top+d.height<=H+1e-8);assert(d.width<=containedWidth(top,s.m)+1e-8);assert(near(d.left+d.width/2,s.plane.left+W/2));}}}}
});
test('source mismatch/offscreen uses same real conveyor without fabricated drop and exact canonical row',()=>{const s=setup(8),p=projectLive(input(s),400,s.plane,{...s.source,eventKey:'wrong'});assert(!p.drop);assert.equal(p.motion,'roll');assert(p.rows.some(r=>r.key===s.plan.eventKey));const off=projectLive(input(s),400,s.plane,{...s.source,card:{...s.source.card,left:-1000}});assert(!off.drop);});
test('DOM actual row identity remains stable, projection writes only real keyed nodes',()=>{const s=setup(6),nodes=s.records.map(eventKey=>{const attrs=new Map(),values=new Map();return {dataset:{eventKey},attrs,values,setAttribute:(k,v)=>attrs.set(k,v),removeAttribute:k=>attrs.delete(k),style:{setProperty:(k,v)=>values.set(k,v),removeProperty:k=>values.delete(k)}}}),before=nodes.slice(),incoming=nodes.at(-1);applyProjection(nodes,frame(s,250));assert(!incoming.attrs.has('data-stream-depth'));applyProjection(nodes,frame(s,ROLL_MS));assert(incoming.attrs.has('data-stream-depth'));assert.equal(incoming.values.get('--stream-text-opacity'),'1');assert(nodes.every((row,i)=>row===before[i]));assert.equal(new Set(nodes.map(n=>n.dataset.eventKey)).size,nodes.length);});
test('strict serial FIFO controller, actual phase timing, cancellation and reduced motion',async()=>{let now=0,id=0;const q=new Map(),driver={now:()=>now,requestFrame:f=>{q.set(++id,f);return id},cancelFrame:k=>q.delete(k)},roll=new ConveyorRoll(driver),controller=new AbortController(),states=[];const s1=setup(6),s2=setup(7);const run=(s,signal=controller.signal)=>roll.run(s.plan,signal,(stage,plan)=>states.push({stage:stage.phase,key:plan.eventKey}));const next=dt=>{now+=dt;const a=[...q.values()];q.clear();a.forEach(f=>f(now))};const first=run(s1);assert.equal(await run(s2),false);next(180);next(180);next(180);next(180);assert(await first);assert.deepEqual([...new Set(states.map(x=>x.stage))],['roll','settled']);assert(states.every(x=>x.key===s1.plan.eventKey));const second=run(s2);next(360);next(360);assert(await second);const firstSecond=states.findIndex(x=>x.key===s2.plan.eventKey);assert.equal(states.slice(0,firstSecond).at(-1).stage,'settled');const ctl=new AbortController(),aborted=run(setup(8),ctl.signal);next(100);ctl.abort();assert.equal(await aborted,false);assert.equal(q.size,0);assert.equal(states.at(-1).stage,'roll');assert.equal(await roll.run(setup(9).plan,controller.signal,()=>assert.fail(),true),false);});

test('marker full bounds required: partially offscreen tiny source or impossibly narrow plane falls back to rail; offset-aware final x',()=>{
 const s=setup(10,300,120);const tiny={...s.source,graph:{left:0,top:50,width:900,height:450},card:{left:0,top:100,width:2,height:20}};assert(!projectLive(input(s),0,s.plane,tiny).drop);
 const narrow=setup(10,4,120);assert(!projectLive(input(narrow),260,narrow.plane,narrow.source).drop);
 const partial={...s.source,graph:{left:500,top:50,width:500,height:450},card:{left:499,top:100,width:8,height:20}};assert(!projectLive(input(s),0,s.plane,partial).drop);
 const shifted={...s,m:{planeWidth:300,planeHeight:126,contentWidth:276,centerOffset:12,topOffset:3},plane:{left:250,top:497,width:300,height:126}},last=frame(shifted,ROLL_MS-.000001).drop,settled=frame(shifted,ROLL_MS).rows.at(-1);assert(last);assert(near(last.left+last.width/2,412));assert(near(last.top,shifted.plane.top+shifted.m.topOffset+settled.top));assert(near(last.width,settled.width));assert(near(last.height,settled.height));
 for(let i=0;i<100;i++){const d=frame(shifted,ROLL_MS*i/100).drop;assert(d);assert(d.left>=0&&d.top>=0&&d.left+d.width<=shifted.source.viewport.width&&d.top+d.height<=shifted.source.viewport.height);if(d.phase==='unfold')assert(near(d.left+d.width/2,412))}
});

test('continuous tangent at every queued receipt boundary, with smooth idle entrance/exit',()=>{
 const h=.001,a=(t,carryIn=false,carryOut=false)=>stageAt(t,carryIn,carryOut).advance;
 const speed=(before,after)=>(after-before)/h*ROLL_MS;
 assert(Math.abs(speed(a(0),a(h)))<.0001);
 assert(Math.abs(speed(a(ROLL_MS-h),a(ROLL_MS)))<.0001);
 assert(Math.abs(speed(a(ROLL_MS-h,false,true),a(ROLL_MS,false,true))-1)<.0001);
 assert(Math.abs(speed(a(0,true,false),a(h,true,false))-1)<.0001);
 for(const b of [false,true])for(const c of [false,true]){
  let previous=0;for(let i=0;i<=720;i++){const t=ROLL_MS*i/720,v=a(t,b,c);assert(v>=previous&&v<=1);previous=v}
  const t=ROLL_MS/2;assert.equal(a(t,b,c),.5);
  assert(Math.abs(speed(a(t-h,b,c),a(t,b,c))-1)<.0001);
  assert(Math.abs(speed(a(t,b,c),a(t+h,b,c))-1)<.0001)
 }
 // Choosing whether to coast out only at the shared midpoint changes no
 // previously observed position or velocity, including a late new receipt.
 for(let i=0;i<=360;i++)assert.equal(a(i,false,false),a(i,false,true));
});

test('rapid actual-key receipts use one continuous roll with exact shared row geometry',async()=>{
 let now=0,id=0,waiting=0;const q=new Map(),driver={now:()=>now,requestFrame:f=>{q.set(++id,f);return id},cancelFrame:k=>q.delete(k)},roll=new ConveyorRoll(driver),signal=new AbortController().signal,stages=[];
 const tick=dt=>{now+=dt;const pending=[...q.values()];q.clear();pending.forEach(f=>f(now))};
 const s1=setup(12),s2=setup(13),s3=setup(14),run=(s,carryIn)=>roll.run(s.plan,signal,(stage,p,elapsed)=>stages.push({stage,key:p.eventKey,frame:projectLive(input(s),elapsed,s.plane,s.source,stage)}),false,{carryIn,hasNext:()=>waiting>0});
 const first=run(s1,false);tick(180);waiting=2;tick(180);tick(180);tick(180);assert(await first);const end1=stages.at(-1);assert(end1.stage.carryOut);
 waiting--;const second=run(s2,end1.stage.carryOut);const start2=stages.at(-1);assert.deepEqual(start2.frame.rows,end1.frame.rows);assert.equal(start2.frame.logicalScrollTop,end1.frame.logicalScrollTop);
 for(let i=0;i<4;i++)tick(180);assert(await second);const end2=stages.at(-1);assert(end2.stage.carryOut);
 waiting--;const third=run(s3,end2.stage.carryOut);assert.deepEqual(stages.at(-1).frame.rows,end2.frame.rows);
 for(let i=0;i<4;i++)tick(180);assert(await third);assert(!stages.at(-1).stage.carryOut);assert.equal(q.size,0);
 const settled=stages.filter(s=>s.stage.phase==='settled');assert.deepEqual(settled.map(s=>s.key),[s1.plan.eventKey,s2.plan.eventKey,s3.plan.eventKey]);assert(!settled.some(s=>s.frame.drop));
 for(const {frame,key} of stages)assert.equal(frame.rows.filter(r=>r.key===key).length,frame.drop?0:1);
});

test('drop has a continuous positive vertical tangent through horizontal alignment/contact and matching final visual style',()=>{
 const s=setup(12),delta=.001,position=t=>{const d=frame(s,t).drop;return d.top+d.height/2};
 for(const t of [.36,.65].map(x=>x*ROLL_MS)){
  const l=(position(t)-position(t-delta))/delta,r=(position(t+delta)-position(t))/delta;
  assert(l>0&&r>0);assert(Math.abs(l-r)<.001,JSON.stringify({t,l,r}));
 }
 const d=frame(s,ROLL_MS-.000001).drop,r=frame(s,ROLL_MS).rows.at(-1);
 assert(near(d.stripPercent,r.stripPercent)&&near(d.shapeRadius,3)&&near(d.stripInset,1)&&near(d.opacity,r.opacity)&&near(d.textOpacity,r.textOpacity));
 for(const carryIn of [false,true])for(const carryOut of [false,true]){
  let previousY=-Infinity;
  for(let i=0;i<720;i++){
   const f=projectLive(input(s),i,s.plane,s.source,stageAt(i,carryIn,carryOut)),d=f.drop;
   assert(d);const y=d.top+d.height/2;assert(y>=previousY-1e-8);previousY=y;
   if(d.phase==='unfold'){const top=d.top-s.plane.top;assert(top+1e-7>=f.rows.at(-1).top+f.rows.at(-1).height);assert(top+d.height<=s.H+1e-7);}
  }
 }
});

test('large retained history patches only visible and newly exiting rows, not every archived node per frame',()=>{
 const records=keys(4096),H=120,m=metrics(780,H),writes=new Set(),nodes=new Map(records.map(eventKey=>[eventKey,{dataset:{eventKey},style:{setProperty:()=>writes.add(eventKey),removeProperty:()=>writes.add(eventKey)},setAttribute:()=>writes.add(eventKey),removeAttribute:()=>writes.add(eventKey)}]));
 const before=projectConveyor({records,height:H,metrics:m,logicalScrollTop:0});const first=applyVisibleProjection(nodes,new Set(),before);assert.equal(writes.size,5);
 writes.clear();const next=projectConveyor({records,height:H,metrics:m,logicalScrollTop:records.length*24-H});const last=applyVisibleProjection(nodes,first,next);assert.equal(writes.size,10);
 writes.clear();applyVisibleProjection(nodes,last,next);assert.equal(writes.size,5);assert.deepEqual([...writes],[...last]);assert.equal(nodes.size,4096);
});
