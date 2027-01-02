import { TestBed, DeferBlockBehavior } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import { MessageBody } from './message-body';
import { RichBatchResolver } from './rich/rich-reference-store';
import { projectMessageBlocks } from './message-blocks';

const png='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==';
describe('shared structured rich message',()=>{
 it('renders admitted formulas, SVG and PNG in the actual Angular template without active HTML or remote images',async()=>{
  TestBed.configureTestingModule({imports:[MessageBody],deferBlockBehavior:DeferBlockBehavior.Playthrough});
  await TestBed.compileComponents();
  const fixture=TestBed.createComponent(MessageBody),root:HTMLElement=fixture.nativeElement;
  const text=[
    '# 正文',
    '~~~latex\n\\frac{a}{b}\n~~~',
    '~~~svg\n<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><rect width="10" height="10"/></svg>\n~~~',
    '![结果](data:image/png;base64,'+png+')',
    '![外部](https://untrusted.invalid/image.png)',
    '~~~html\n<script>alert(1)</script>\n~~~'
  ].join('\n\n');
  fixture.componentRef.setInput('blocks',projectMessageBlocks(text,true));
  await fixture.whenStable();
  expect(root.querySelector('math mfrac')).not.toBeNull();
  expect(root.querySelector('svg rect')).not.toBeNull();
  const images=[...root.querySelectorAll('img')];
  expect(images).toHaveLength(1);
  expect(images[0]?.getAttribute('src')).toBe('data:image/png;base64,'+png);
  expect(root.querySelector('script,iframe,object,a')).toBeNull();
  expect(root.textContent).toContain('alert(1)');
  fixture.destroy();
 });
 it('uses one rich budget for the whole message and does not interpret user/plain messages',()=>{
  const input=Array.from({length:34},()=> '~~~latex\nx^2\n~~~').join('\n\n');
  const rich=projectMessageBlocks(input,true);
  const resolver=TestBed.inject(RichBatchResolver);
  const projections=rich.filter(block=>block.reference).map(block=>resolver.resolve(block.reference!));
  expect(projections.filter(projection=>projection.kind==='math')).toHaveLength(32);
  expect(projections.filter(projection=>projection.kind==='source')).toHaveLength(2);
  expect(projectMessageBlocks(input,false)).toEqual([{kind:'paragraph',runs:[{text:input,style:'plain'}]}]);
 });
});
