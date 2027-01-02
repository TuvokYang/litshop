import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import {RichFence} from './rich-fence.js';
import {projectRichFences,type RichProjection,type RichFenceInput} from './rich-projection.js';

const png='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==';
const uri='data:image/png;base64,'+png;
const svg='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect x="2" y="2" width="20" height="15" fill="#123456"/><path d="M0 10L20 20" stroke="red"/><text x="30" y="20">图</text></svg>';
function setup(){
 TestBed.configureTestingModule({imports:[RichFence]});
 const fixture=TestBed.createComponent(RichFence),root:HTMLElement=fixture.nativeElement;
 const display=async(projection:RichProjection)=>{fixture.componentRef.setInput('projection',projection);await fixture.whenStable();};
 const render=async(input:RichFenceInput)=>display(projectRichFences([input])[0]!);
 return {fixture,root,render,display};
}
describe('closed rich content Angular boundary',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('renders actual KaTeX MathML in native namespace, not generated HTML or source',async()=>{
  const {root,render}=setup();
  await render({language:'latex',source:String.raw`\frac{a^2}{\sqrt{b}}`});
  const math=root.querySelector('math');
  expect(math?.namespaceURI).toBe('http://www.w3.org/1998/Math/MathML');
  expect(math?.querySelector('mfrac')).not.toBeNull();
  expect(math?.querySelector('msup')).not.toBeNull();
  expect(math?.querySelector('msqrt')).not.toBeNull();
  expect(math?.querySelector('annotation')).toBeNull();
  expect(root.querySelector('pre')).toBeNull();
  expect(root.textContent).not.toContain('\\frac');
 });
 it('rejects unsafe, unbounded or malformed formulas and keeps their original source inert',async()=>{
  const {root,render}=setup();
  for(const formula of [String.raw`\href{https://bad.invalid}{x}`,String.raw`\includegraphics{file:///private}`,String.raw`\def\a{\a}\a`,'\\frac{','x'.repeat(8193)]){
   await render({language:'latex',source:formula});
   expect(root.querySelector('math')).toBeNull();
   expect(root.querySelector('pre')?.textContent).toBe(formula);
   expect(root.querySelector('a,img')).toBeNull();
  }
 });
 it('renders only closed inert SVG geometry and rejects all resource/active attributes and nested executable tags',async()=>{
  const {root,render}=setup();
  await render({language:'svg',source:svg});
  expect(root.querySelector('rect')?.namespaceURI).toBe('http://www.w3.org/2000/svg');
  expect(root.querySelector('rect')?.getAttribute('fill')).toBe('#123456');
  expect(root.querySelector('path')).not.toBeNull();
  for(const active of ['<script>alert(1)</script>','<foreignObject><div>evil</div></foreignObject>','<image href="https://bad.invalid/a"/>','<use href="#outside"/>','<rect fill="url(https://bad.invalid/x)"/>','<rect onload="evil()"/>','<rect style="fill:red"/>','<animate attributeName="x"/>']){
   const source=svg.replace('</svg>',active+'</svg>');
   await render({language:'svg',source});
   expect(root.querySelector('svg,script,iframe,img')).toBeNull();expect(root.querySelector('pre')?.textContent).toBe(source);
  }
 });
 it('accepts only exact checked static PNG data for fenced and inline rendering and blocks forged projections',async()=>{
  const {root,render,display}=setup();
  await render({language:'png',source:png});
  const img=root.querySelector('img')!;
  expect(img.getAttribute('src')).toBe(uri);expect(img.width).toBe(1);expect(img.height).toBe(1);
  await render({kind:'inline-image',source:uri,alt:'真实图片'});
  expect(root.querySelector('img')?.getAttribute('alt')).toBe('真实图片');
  for(const source of ['https://bad.invalid/a.png','file:///secret.png','data:image/svg+xml;base64,'+png,uri+'\n',uri.slice(0,55)+(uri[55]==='A'?'B':'A')+uri.slice(56)]){
   await render({kind:'inline-image',source,alt:'拒绝'});
   expect(root.querySelector('img')).toBeNull();
  }
  await display({kind:'png',image:{src:'https://bad.invalid/forged.png',width:1,height:1,alt:'forged'}});
  expect(root.querySelector('img')).toBeNull();
 });
 it('uses a shared message budget and freezes all admitted trees; untrusted HTML remains literal',async()=>{
  const many=projectRichFences(Array.from({length:33},()=>({language:'latex',source:'x^2'})));
  expect(many.filter(x=>x.kind==='math')).toHaveLength(32);expect(many[32]?.kind).toBe('source');
  const {root,render,display}=setup();
  const good=projectRichFences([{source:svg,language:'svg'}])[0]!;
  if(good.kind!=='svg')throw Error('fixture invalid');
  expect(Object.isFrozen(good.tree)).toBe(true);
  expect(Object.isFrozen(good.tree.attributes[0])).toBe(true);
  expect(Object.isFrozen(good.tree.children)).toBe(true);
  await display({...good,tree:{...good.tree,tag:'script'}});
  expect(root.querySelector('svg,script')).toBeNull();
  const raw='<details open><script>evil()</script><img src="file:///private"></details>';
  await render({language:'html',source:raw});
  expect(root.querySelector('details,img,script')).toBeNull();expect(root.querySelector('pre')?.textContent).toBe(raw);
 });
 it('renders exact sealed static HTML fences, rejects active markup/resources or arbitrary attributes as whole source',async()=>{
  const {root,render,display}=setup();
  const good='<section><h3>Writer report</h3><p>Verified <strong>result</strong></p><table><tr><th colspan="2">Measured</th></tr><tr><td>1</td><td>2</td></tr></table><details open><summary>Details</summary><p>Source</p></details></section>';
  await render({language:'html',source:good});
  expect(root.querySelector('section')?.namespaceURI).toBe('http://www.w3.org/1999/xhtml');
  expect(root.querySelector('h3')?.textContent).toBe('Writer report');
  expect(root.querySelector('th')?.getAttribute('colspan')).toBe('2');
  expect(root.querySelector('details')?.hasAttribute('open')).toBe(true);
  expect(root.querySelector('pre.rich-fallback')).toBeNull();
  for(const invalid of [
    '<section id="host"><h3>Wrong</h3></section>','<section style="display:none"><h3>Wrong</h3></section>',
    '<section onclick="evil()"><h3>Wrong</h3></section>','<section class="host"><h3>Wrong</h3></section>',
    '<section><script>evil()</script></section>','<section><iframe src="https://bad.invalid/"></iframe></section>',
    '<section><a href="https://bad.invalid/">Link</a></section>','<section><img src="https://bad.invalid/a.png"></section>',
    '<section><unknown>Unknown</unknown></section>',
    '<html style="display:none"><body onload="evil()"><section>Wrong</section></body></html>',
    '<!doctype html><section>Wrong</section>','<section>Before<html>After</section>',
    '<section><p onclick="evil()" onclick="again()">Wrong</p></section>','<section><table><tr><td colspan="100">Wrong</td></tr></table></section>',
  ]){
   await render({language:'html',source:invalid});
   expect(root.querySelector('section,iframe,script,img,a')).toBeNull();
   expect(root.querySelector('pre.rich-fallback')?.textContent).toBe(invalid);
  }
  const staticImage='<section><img src="'+uri+'" alt="Checked"></section>';
  await render({language:'html',source:staticImage});
  expect(root.querySelector('img')?.getAttribute('src')).toBe(uri);
  expect(root.querySelector('img')?.getAttribute('width')).toBe('1');
  await render({language:'html',source:'<section><img src="'+uri+'" onerror="evil()"></section>'});
  expect(root.querySelector('img')).toBeNull();
  const projection=projectRichFences([{language:'html',source:good}])[0]!;
  if(projection.kind!=='html')throw Error('fixture invalid');
  await display({...projection,tree:{...projection.tree,tag:'script'}});
  expect(root.querySelector('script,section')).toBeNull();
 });

});
