import {TestBed} from '@angular/core/testing';
import {afterEach,beforeEach,describe,expect,it,vi} from 'vitest';
import {ArtifactPanel} from './artifact-panel.js';
import type {ArtifactKind,ArtifactRef,ResearchSnapshot} from '../../../../src/contracts.js';

const project='8c2c0302-e4bd-4dc4-b51d-63f31c989a41',task='e66595d4-64a2-4ca8-832c-974ec9716334';
const first='76d64c0f-7310-4ee7-838d-a0679bd54bcb',second='1d0bd3e9-657b-4ae9-aa17-1e5a161042d3';
function ensureWebCrypto():void{
 if(globalThis.crypto?.subtle)return;
 // jsdom may expose only getRandomValues; use the real Node Web Crypto
 // implementation for SHA-256, not a fake matcher/digest.
 const process=(globalThis as unknown as {process?:{getBuiltinModule(name:string):{webcrypto:Crypto}}}).process;
 if(!process)throw Error('Test Web Crypto is unavailable');
 vi.stubGlobal('crypto',process.getBuiltinModule('node:crypto').webcrypto);
}
async function artifact(kind:ArtifactKind,sourceText:string,id=first,name=kind==='source'?'source.md':kind==='html'?'report.html':'plot.svg'):Promise<ArtifactRef>{
 const digest=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(sourceText));
 const sha256=Array.from(new Uint8Array(digest),b=>b.toString(16).padStart(2,'0')).join('');
 return {projectId:project,receiptId:id,kind,documentHandle:'ticket-opaque-'+id,file:{workspaceId:'workspace',generation:7,relativePath:'results/'+name,sha256},actions:kind==='source'?['open']:['open','preview']};
}
function snapshot(artifacts:ArtifactRef[],revision=19):ResearchSnapshot{
 const artifactCapabilities:ResearchSnapshot['artifactCapabilities']={};
 for(const a of artifacts)artifactCapabilities[a.kind]=a.actions.slice();
 return {projectId:project,taskId:task,revision,taskTitle:'研究成果',status:'running',todos:[],messages:[],canSend:false,canStop:false,canAttach:false,queueModes:[],queue:[],attachments:[],artifacts,artifactCapabilities};
}
function raw(s:ResearchSnapshot,a:ArtifactRef,sourceText:string,extra:Record<string,unknown>={}){
 return {projectId:s.projectId,taskId:s.taskId,viewRevision:s.revision,artifact:a,sourceText,...extra};
}
async function setup(s:ResearchSnapshot){
 TestBed.configureTestingModule({imports:[ArtifactPanel]});
 const fixture=TestBed.createComponent(ArtifactPanel),root:HTMLElement=fixture.nativeElement;
 fixture.componentRef.setInput('snapshot',s);await fixture.whenStable();
 const accept=async(value:unknown)=>{const ok=await fixture.componentInstance.applyArtifactDocument(value);await fixture.whenStable();return ok;};
 const button=(label:string)=>Array.from(root.querySelectorAll('button')).find(b=>b.getAttribute('aria-label')===label||b.textContent===label)!;
 return {fixture,root,accept,button};
}
describe('owner-verified artifact tabs',()=>{
 beforeEach(ensureWebCrypto);
 afterEach(()=>{TestBed.resetTestingModule();vi.restoreAllMocks();vi.unstubAllGlobals();});
 it('renders verified exact source text and relative path only; rejects malformed path, wrong digest and extra URL',async()=>{
  const source='你好\r\n<script>never execute</script>',a=await artifact('source',source),s=snapshot([a]),t=await setup(s);
  expect(await t.accept(raw(s,a,'changed'))).toBe(false);
  expect(await t.accept(raw(s,{...a,file:{...a.file,relativePath:'../../secret'}},source))).toBe(false);
  expect(await t.accept(raw(s,a,source,{url:'https://bad.invalid/file'}))).toBe(false);
  expect(await t.accept(raw(s,a,source))).toBe(true);
  expect(t.root.querySelector('pre')?.textContent).toBe(source);
  expect(t.root.querySelector('script,iframe,img[src^="http"]')).toBeNull();
  expect(t.root.querySelector('.artifact-tab-relative')?.textContent).toBe('results/source.md');
  expect(t.root.querySelector('.artifact-view-modes')).toBeNull();
 });
 it('keeps HTML preview inert, groups real table rows and switches source without retaining revoked permission',async()=>{
  const source='<h1>Owner source</h1><script>evil()</script>',a=await artifact('html',source),s=snapshot([a]),t=await setup(s);
  const rendered={kind:'htmlDocument',omittedResources:2,blocks:[{kind:'text',style:'heading',headingLevel:2,text:'真实结果'},
   {kind:'text',style:'paragraph',text:'<img src="https://bad.invalid/a">'},
   {kind:'tableRow',cells:[{header:true,text:'指标'},{header:true,text:'值'}]},
   {kind:'tableRow',cells:[{header:false,text:'误差'},{header:false,text:'0.1'}]},{kind:'divider'}]};
  expect(await t.accept(raw(s,a,source,{rendered}))).toBe(true);
  expect(t.root.querySelector('h2')?.textContent).toBe('真实结果');
  expect(t.root.querySelector('.artifact-static-status')?.textContent).toBe('静态 · 未运行 JS/CSS');
  expect(t.root.querySelectorAll('.artifact-static-table')).toHaveLength(1);
  expect(t.root.querySelectorAll('tr')).toHaveLength(2);
  expect(t.root.querySelector('p')?.textContent).toContain('<img');
  expect(t.root.querySelector('.artifact-static-preview img,script,iframe')).toBeNull();
  const toggle=t.root.querySelector<HTMLButtonElement>('.artifact-view-toggle')!;
  expect(t.root.querySelectorAll('.artifact-view-modes button')).toHaveLength(1);
  expect(toggle.getAttribute('aria-label')).toBe('源码');
  expect(toggle.querySelector('path')?.getAttribute('d')).toBe('m9 6-6 6 6 6m6-12 6 6-6 6');
  toggle.click();await t.fixture.whenStable();expect(t.root.querySelector('pre')?.textContent).toBe(source);
  expect(toggle.getAttribute('aria-label')).toBe('渲染');expect(toggle.querySelector('circle')).not.toBeNull();
  toggle.click();await t.fixture.whenStable();expect(t.root.querySelector('h2')).not.toBeNull();
  // Even hash-valid bytes cannot create an interactive capability in this
  // static owner. A future independent verified renderer owns that proof.
  expect(await t.accept(raw(s,a,source,{rendered,interactive:true}))).toBe(false);
  expect(t.root.querySelector('iframe,script')).toBeNull();
  toggle.click();await t.fixture.whenStable();expect(t.root.querySelector('pre')?.textContent).toBe(source);
  t.fixture.componentRef.setInput('snapshot',{...s,artifactCapabilities:{html:['preview']}});
  await t.fixture.whenStable();
  expect(t.root.querySelector('.artifact-tab-source')).toBeNull();
  expect(t.root.querySelector('.artifact-view-modes')).toBeNull();
  expect(t.root.querySelector('h2')).not.toBeNull();
  t.fixture.componentRef.setInput('snapshot',{...s,revision:20});await t.fixture.whenStable();
  expect(t.fixture.componentInstance.available()).toBe(false);expect(t.root.querySelector('h2')).toBeNull();
 });
 it('uses the verified safe disclosure in the existing artifact panel and preserves its actual open state across equivalent owner polls',async()=>{
  const source='<details><summary>实验细节</summary><p>记录</p></details>',a=await artifact('html',source),s=snapshot([a]),t=await setup(s);
  const rendered={kind:'htmlDocument',omittedResources:0,blocks:[{kind:'text',style:'paragraph',text:'实验细节 记录'}]};
  expect(await t.accept(raw(s,a,source,{rendered}))).toBe(true);
  const detail=t.root.querySelector<HTMLDetailsElement>('details')!;
  expect(detail.querySelector('summary')?.textContent).toBe('实验细节');expect(detail.open).toBe(false);
  detail.querySelector('summary')!.click();await t.fixture.whenStable();
  expect(detail.open).toBe(true);
  t.fixture.componentRef.setInput('snapshot',{...s});await t.fixture.whenStable();
  expect(t.root.querySelector('details')).toBe(detail);expect(detail.open).toBe(true);
  t.fixture.componentRef.setInput('snapshot',{...s,artifactCapabilities:{html:['open']}});await t.fixture.whenStable();
  expect(t.root.querySelector('details')).toBeNull();expect(t.root.querySelector('pre')?.textContent).toBe(source);
 });
 it('rejects a real asynchronous owner digest after the snapshot changed',async()=>{
  const source='source',a=await artifact('source',source),s=snapshot([a]),t=await setup(s);
  const pending=t.fixture.componentInstance.applyArtifactDocument(raw(s,a,source));
  t.fixture.componentRef.setInput('snapshot',{...s,revision:20});
  expect(await pending).toBe(false);await t.fixture.whenStable();
  expect(t.fixture.componentInstance.available()).toBe(false);
 });
 it('selects, folds and closes actual owner tabs with stable tab identity',async()=>{
  const a=await artifact('source','one'),b=await artifact('source','two',second,'second.md'),s=snapshot([a,b]),t=await setup(s);
  expect(await t.accept(raw(s,a,'one'))).toBe(true);
  const old=t.root.querySelector('[data-artifact-tab="'+a.receiptId+'"]');
  expect(await t.accept(raw(s,b,'two'))).toBe(true);
  expect(t.root.querySelector('[data-artifact-tab="'+a.receiptId+'"]')).toBe(old);
  const tab=t.root.querySelector<HTMLButtonElement>('[data-artifact-tab="'+a.receiptId+'"]')!;
  tab.click();await t.fixture.whenStable();expect(t.root.querySelector('pre')?.textContent).toBe('one');
  t.button('折叠预览').click();await t.fixture.whenStable();expect(t.fixture.componentInstance.collapsed()).toBe(true);expect(t.root.querySelector('pre')).toBeNull();
  t.button('展开预览').click();await t.fixture.whenStable();expect(t.root.querySelector('pre')?.textContent).toBe('one');
  t.button('关闭 source.md').click();await t.fixture.whenStable();expect(t.root.querySelector('pre')?.textContent).toBe('two');
  t.button('关闭 second.md').click();await t.fixture.whenStable();expect(t.fixture.componentInstance.available()).toBe(false);
 });
 it('renders only verified canonical SVG pixel raster on canvas and blocks preview-only source exposure',async()=>{
  const source='<svg xmlns="http://www.w3.org/2000/svg"/>',a=await artifact('svg',source),s:ResearchSnapshot={...snapshot([a]),artifactCapabilities:{svg:['preview']}},t=await setup(s);
  const put=vi.fn(),create=vi.fn((w:number,h:number)=>({width:w,height:h,data:new Uint8ClampedArray(w*h*4)}));
  vi.spyOn(HTMLCanvasElement.prototype,'getContext').mockReturnValue({createImageData:create,putImageData:put} as unknown as CanvasRenderingContext2D);
  const rendered={kind:'svgRaster',width:2,height:1,rgbaBase64:btoa(String.fromCharCode(255,0,0,255,0,0,255,255))};
  expect(await t.accept(raw(s,a,source,{rendered:{...rendered,width:225}}))).toBe(false);
  expect(await t.accept(raw(s,a,source))).toBe(false);
  expect(await t.accept(raw(s,a,source,{rendered}))).toBe(true);
  expect(t.root.querySelector('canvas')?.width).toBe(2);expect(t.root.querySelector('svg,pre')).toBeNull();
  expect(put).toHaveBeenCalledWith(expect.objectContaining({data:new Uint8ClampedArray([255,0,0,255,0,0,255,255])}),0,0);
  expect(await t.accept(raw(s,a,source,{previewUnavailable:true}))).toBe(true);
  expect(t.root.querySelector('.artifact-tab-source')?.textContent).toBe('预览不可用');expect(t.root.querySelector('canvas,pre')).toBeNull();
 });
});
