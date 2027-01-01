import test from 'node:test';import assert from 'node:assert/strict';import {decodeEvidencePage,decodeEvidenceQuery,validVerification,verificationLabels} from '../dist/research-evidence-presentation.js';
import {decodeLibraryHostMessage} from '../dist/library-contracts.js';
const id=n=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),q={projectId:id(1),generation:'3',viewRevision:8,selection:'references',offset:0};
const verification={unitRevision:'2',bibliography:'metadata_match',original:'not_established',officialReceipts:1,htmlOriginals:0,updatedMs:1700000000000};
const reference={referenceId:id(2),referenceGeneration:'2',unitId:id(3),unitRevision:'2',title:'Original Reference',doi:'10.1234/fixture',association:'attached_exact',verification,claimCount:2};
const claim={sequence:'5',revision:'7',projectGeneration:'3',referenceId:id(2),unitId:id(3),unitRevision:'2',sourceTitle:'Original Reference',sourceDoi:'10.1234/fixture',locator:{kind:'pdf',attachmentVersion:'1',page:3},sourceAvailability:'current_exact_manifest',claimPreview:'Measured value was 42',state:'assessed',grade:'supported',reasonPreview:'Actual recorded assessment',observedTurn:'2'};
test('research evidence read projection refuses fabricated live status, stale source, private bodies and owner authority',()=>{
 assert.ok(validVerification(verification,'2',true));assert.deepEqual(verificationLabels(verification,'zh-CN'),{bibliography:'题录一致',original:'原件尚未核实'});
 const page={...q,total:1,rows:[reference]};assert.ok(decodeEvidencePage(page,q));
 for(const row of [{...reference,verification:{...verification,unitRevision:'1'}},{...reference,association:'detached'},{...reference,title:'Reference',actorId:id(4)},{...reference,verification:{...verification,officialReceipts:0}},{...reference,verification:{...verification,original:'limited_html_integrity'}}])assert.equal(decodeEvidencePage({...page,rows:[row]},q),undefined);
 const cq={...q,selection:'claims'},cp={...cq,total:1,rows:[claim]};assert.ok(decodeEvidencePage(cp,cq));for(const bad of [{...claim,quote:'raw source'},{...claim,actor:id(5)},{...claim,state:'running'},{...claim,state:'unassessed'},{...claim,revision:'9'},{...claim,claimPreview:'中'.repeat(129)},{...claim,sourceAvailability:'verified_original'}, {...claim,locator:{kind:'pdf',attachmentVersion:'1',page:0}}])assert.equal(decodeEvidencePage({...cp,rows:[bad]},cq),undefined);
 assert.equal(decodeEvidenceQuery({...q,approve:true}),undefined);assert.equal(decodeEvidencePage({...page,generation:'4'},q),undefined);
});
test('library detail exact persisted verification excludes claim result and missing records are not fabricated',()=>{
 const snapshot={viewRevision:1,locale:'zh-CN',mode:'detail',items:[],selectedItemId:id(3),detail:{summary:{id:id(3),title:'Original Reference',revision:'2'},creators:[],attachments:0,notes:0,annotations:0,verification},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false};
 assert.ok(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot}));
 assert.equal(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:{...snapshot,detail:{...snapshot.detail,verification:{...verification,updatedMs:undefined}}}}),undefined);
 assert.equal(decodeLibraryHostMessage({version:1,type:'library.snapshot',snapshot:{...snapshot,detail:{...snapshot.detail,verification:{...verification,claim_assessed:true}}}}),undefined);
});

test('evidence free text rejects recognized local filesystem paths but preserves typed locator, citation and units',()=>{
 const cq={...q,selection:'claims'},cp={...cq,total:1,rows:[claim]};for(const bad of ['/home/owner/file.txt','路径：/Users/owner/report','source:C:/Users/owner/report.pdf','file:///tmp/excerpt','source:/private/hidden',String.raw`C:\Users\owner\file`])for(const key of ['sourceTitle','claimPreview','reasonPreview'])assert.equal(decodeEvidencePage({...cp,rows:[{...claim,[key]:bad}]},cq),undefined);
 for(const good of ['Measurement 42 m/s; DOI 10.1234/example','URL:https://doi.org/10.1234/example','Relative locator ../excerpt.txt'])assert.ok(decodeEvidencePage({...cp,rows:[{...claim,claimPreview:good}]},cq));
});
