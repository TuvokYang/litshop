import {test} from 'node:test';import assert from 'node:assert/strict';import {createHash} from 'node:crypto';
import {validateArtifactDocument,resizedArtifactWidth} from '../dist/artifact-tab-panel.js';
test('artifact tabs accept exact current issued source bytes only; no path, URL or preview-only fallback',async()=>{
 const sourceText='# 实验记录\n<script>never execute</script>\n',sha256=createHash('sha256').update(sourceText).digest('hex');
 const artifact={projectId:'p',receiptId:'1d0bd3e9-657b-4ae9-aa17-1e5a161042d3',file:{workspaceId:'workspace',generation:2,relativePath:'results/method.md',sha256},kind:'source',documentHandle:'scoped-opaque-handle-1',actions:['open']};
 const snapshot={projectId:'p',taskId:'t',revision:3,messages:[],artifacts:[artifact],artifactCapabilities:{source:['open']}};
 const exact={projectId:'p',taskId:'t',viewRevision:3,artifact,sourceText};
 assert.deepEqual(await validateArtifactDocument(snapshot,exact),exact);
 for(const forged of [{...exact,viewRevision:2},{...exact,taskId:'foreign'},{...exact,projectId:'foreign'},{...exact,sourceText:'different'},{...exact,sourceText:'A'.repeat(65537)},{...exact,url:'https://example.invalid'},{...exact,artifact:{...artifact,file:{...artifact.file,relativePath:'../../escape'}}},{...exact,artifact:{...artifact,documentHandle:'scoped-other-handle'}}])assert.equal(await validateArtifactDocument(snapshot,forged),undefined);
 assert.equal(await validateArtifactDocument({...snapshot,artifacts:[]},exact),undefined);
 assert.equal(await validateArtifactDocument({...snapshot,artifactCapabilities:{source:['preview']}},exact),undefined);
});

test('preview resize keeps a usable center and uses starting visible width',()=>{
 assert.equal(resizedArtifactWidth(1200,420,-80),500);
 assert.equal(resizedArtifactWidth(1200,420,800),300);
 assert.equal(resizedArtifactWidth(1200,420,-800),680);
 assert.equal(resizedArtifactWidth(710,370,-1000),370);
 assert.equal(resizedArtifactWidth(500,220,0),220);
 assert.equal(resizedArtifactWidth(500,220,30),220);
 assert.equal(resizedArtifactWidth(500,220,-100),250);
 for(let total=0;total<1600;total+=13){
   const width=resizedArtifactWidth(total,Math.min(total,420),-2000);
   assert(width>=0&&width<=680&&total-width+0.01>=Math.min(total*0.5,340));
 }
});
