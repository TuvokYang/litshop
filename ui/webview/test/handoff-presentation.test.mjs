import {test} from 'node:test';
import assert from 'node:assert/strict';
import {decodeHandoffHistory,decodeHandoffDetail,matchHandoffDetail,matchHandoffNavigation} from '../dist/handoff-presentation.js';
const source={kind:'task',id:'11111111-1111-4111-8111-111111111111',title:'证据整理',role:'researcher',location:'exact'};
const target={kind:'task',id:'22222222-2222-4222-8222-222222222222',title:'实验验证',role:'verifier',location:'exact'};
const scope={projectId:'33333333-3333-4333-8333-333333333333',generation:'3',viewRevision:34};
const row={eventId:'44444444-4444-4444-8444-444444444444',sequence:'10',revision:'11',generation:'3',source,target,direction:'outgoing',kind:'verification',state:'api_admitted',summary:'只交接已核对证据',createdMs:1700000000000,updatedMs:1700000001000,attempts:1,referenceCount:1,artifactCount:1,todoCount:1};
const query=(endpoint)=>({...scope,participant:{kind:endpoint.kind,id:endpoint.id}});
const outgoing={...query(source),rows:[row],hasMore:false};
const incoming={...query(target),rows:[{...row,direction:'incoming'}],hasMore:false};
test('same journal event displayed once in each participant, no self or forged cross-project navigation',()=>{
 const a=decodeHandoffHistory(outgoing),b=decodeHandoffHistory(incoming);
 assert.ok(a&&b);assert.equal(a.rows[0].eventId,b.rows[0].eventId);
 assert.equal(a.rows[0].direction,'outgoing');assert.equal(b.rows[0].direction,'incoming');
 const nav={...query(source),eventId:row.eventId,target:{kind:target.kind,id:target.id}};
 assert.deepEqual(matchHandoffNavigation(a,nav),nav);
 assert.equal(matchHandoffNavigation(a,{...nav,target:{kind:source.kind,id:source.id}}),undefined);
 assert.equal(matchHandoffNavigation(a,{...nav,generation:'4'}),undefined);
 assert.equal(matchHandoffNavigation(a,{...nav,eventId:'55555555-5555-4555-8555-555555555555'}),undefined);
 const historical=decodeHandoffHistory({...outgoing,rows:[{...row,target:{...target,role:undefined,location:'historical'}}]});assert.ok(historical);assert.equal(matchHandoffNavigation(historical,nav),undefined);assert.ok(matchHandoffDetail(historical,{...query(source),eventId:row.eventId}));assert.equal(decodeHandoffHistory({...outgoing,rows:[{...row,generation:'2'}]}),undefined);
 assert.equal(decodeHandoffHistory({...incoming,rows:[row]}),undefined);
 for(const r of [{...row,source:target},{...row,kind:'unknown'},{...row,state:'completed'},{...row,generation:'4'},{...row,revision:'9'},{...row,sequence:'35'},{...row,referenceCount:17},{...row,summary:'x\u0000y'}])assert.equal(decodeHandoffHistory({...outgoing,rows:[r]}),undefined);
 assert.equal(decodeHandoffHistory({...outgoing,rows:[row,row]}),undefined);
});
test('lazy detail carries display-safe actual refs and relative files only with exact row witness',()=>{
 const h=decodeHandoffHistory(outgoing),q={...query(source),eventId:row.eventId};
 assert.deepEqual(matchHandoffDetail(h,q),q);
 const d={...q,references:[{status:'attached',doi:'10.1000/example',page:3}],artifacts:['results/table.csv'],todoCount:1,verification:{category:'experiment_reproduction',outcome:'supported',summary:'核验通过',referenceCount:1,artifactCount:1}};
 assert.ok(decodeHandoffDetail(d,q,row));
 assert.equal(decodeHandoffDetail({...d,artifacts:['../secret.txt']},q,row),undefined);
 assert.equal(decodeHandoffDetail({...d,artifacts:['/absolute/private']},q,row),undefined);
 assert.equal(decodeHandoffDetail({...d,references:[{...d.references[0],unitId:'not-for-render'}]},q,row),undefined);
 assert.equal(decodeHandoffDetail({...d,verification:{...d.verification,referenceCount:2}},q,row),undefined);
});

test('routed signal card preserves only precise port, schema, graph revision and actual turn, never raw epoch',()=>{
 const route={outputPort:'verification_failed',inputSlot:'correction_input',graphRevision:'3',schemaKind:5,schemaVersion:1,sourceTurn:'8',protocol:'xml'};
 assert.ok(decodeHandoffHistory({...outgoing,rows:[{...row,route}]}));
 assert.equal(decodeHandoffHistory({...outgoing,rows:[{...row,route:{...route,sourceSessionEpoch:source.id}}]}),undefined);
 assert.equal(decodeHandoffHistory({...outgoing,rows:[{...row,route:{...route,schemaKind:2}}]}),undefined);
});

test('owner-reviewed archived handoff provenance is exact on both sides and cannot be a graph signal',()=>{
 const provenance={ownerReviewed:true,archivedSourceStatus:'cancelled'};
 const historical={...row,kind:'phase_report',ownerReplacement:provenance,source:{...source,location:'historical',role:undefined}};
 const a=decodeHandoffHistory({...outgoing,rows:[historical]});
 const b=decodeHandoffHistory({...incoming,rows:[{...historical,direction:'incoming'}]});
 assert(a&&b);assert.deepEqual(a.rows[0].ownerReplacement,b.rows[0].ownerReplacement);
 for(const bad of [{...provenance,ownerReviewed:false},{...provenance,archivedSourceStatus:'invalidated'},{...provenance,archivedSourceStatus:'running'},{...provenance,actorId:source.id}])assert.equal(decodeHandoffHistory({...outgoing,rows:[{...historical,ownerReplacement:bad}]}),undefined);
 assert.equal(decodeHandoffHistory({...outgoing,rows:[{...historical,kind:'result'}]}),undefined);
 assert.equal(decodeHandoffHistory({...outgoing,rows:[{...historical,route:{outputPort:'result',inputSlot:'input',graphRevision:'3',schemaKind:2,schemaVersion:1,sourceTurn:'8',protocol:'native'}}]}),undefined);
 assert.equal(decodeHandoffHistory({...outgoing,rows:[{...historical,ownerReplacement:undefined}]}).rows[0].ownerReplacement,undefined);
});
