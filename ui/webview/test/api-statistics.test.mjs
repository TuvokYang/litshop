import test from 'node:test';
import assert from 'node:assert/strict';
import {binApiHistory} from '../dist/api-statistics.js';
const hour=3600000,t=Date.UTC(2026,11,31,8),m={tokenBasis:'observed_model_calls',observedModelCalls:2,inputTotal:80,write:20,readCache:40,writeCache:0,rpm:4};
const turn=(endedMs,metrics,dt=30000)=>({index:0,startedMs:endedMs-dt,endedMs,metrics});
test('hourly window follows archived completion; unknown buckets are gaps, not zero samples',()=>{
  const bs=binApiHistory([turn(t-2*hour,m),turn(t,m)],'hour');
  assert.equal(bs.length,24);assert.equal(bs.at(-1).start,t);assert.equal(bs.at(-2).turns,0);assert.deepEqual(bs.at(-2).values,{});
  assert.deepEqual(bs.at(-1).values,{input:80,output:20,readCache:40,writeCache:0,hit:50,tpm:200,total:100,rpm:4});
});
test('daily cache rate uses known weighted inclusive input; TPM does not double-count caches',()=>{
  const bs=binApiHistory([turn(t,m),turn(t+hour,{...m,inputTotal:120,readCache:30,rpm:2},60000)],'day');
  const v=bs.at(-1).values;assert.equal(bs.length,30);assert.equal(v.input,200);assert.equal(v.hit,35);assert.equal(v.total,240);assert.equal(v.tpm,160);assert.equal(v.rpm,4/1.5);
});
test('never invents total/rate/zero for missing, unknown scope, or unobserved provider',()=>{
  for(const x of [undefined,{observedModelCalls:0},{...m,tokenBasis:'legacy_response_unknown_scope',rpm:undefined},{...m,inputTotal:undefined,rpm:undefined}]){
    const v=binApiHistory([turn(t,x)],'hour').at(-1).values;
    for(const k of ['input','total','tpm','rpm'])assert.equal(v[k],undefined,k);
  }
  assert.equal(binApiHistory([turn(t,{...m,tokenBasis:undefined})],'hour').at(-1).values.tpm,undefined);
  for(const k of ['input','output','writeCache','total','rpm','tpm'])assert.equal(binApiHistory([turn(t,m),turn(t+2000,undefined)],'hour').at(-1).values[k],undefined);
});
test('only closed turns affect the focused window, no fallback synthetic samples',()=>{
  assert.deepEqual(binApiHistory([{startedMs:t,metrics:m}], 'day'),[]);
  assert.deepEqual(binApiHistory([],'hour'),[]);
  const v=binApiHistory([turn(t,{...m,inputTotal:0,readCache:0,write:0,cacheHitPercent:undefined})],'hour').at(-1).values;
  assert.equal(v.hit,undefined);assert.equal(v.total,0);assert.equal(v.tpm,0);
});
