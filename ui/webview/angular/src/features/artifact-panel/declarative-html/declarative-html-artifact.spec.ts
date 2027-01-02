import {describe,expect,it} from 'vitest';
import {projectDeclarativeDisclosureSource,verifiedDeclarativeDisclosure} from './declarative-html-artifact.js';

describe('artifact native disclosure safe subset',()=>{
 const details='<details><summary>Result details</summary><p>Measured evidence</p></details>';
 it('uses the genuine branded closed HTML tree for fragment and narrowly wrapped document',()=>{
  for(const raw of [details,'<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Results</title></head><body>'+details+'</body></html>']){
   const p=projectDeclarativeDisclosureSource(raw);expect(p?.kind).toBe('html');expect(verifiedDeclarativeDisclosure(p!)).toBe(p);
   expect(p?.tree.children).toMatchObject([{tag:'details',children:[{tag:'summary'},{tag:'p'}]}]);
  }
  expect(projectDeclarativeDisclosureSource('<details open><summary>Open</summary><p>Text</p></details>')?.tree.children[0]).toMatchObject({tag:'details',attributes:[['open','']]});
 });
 it('refuses unsupported/active content rather than silently inventing behavior',()=>{
  for(const raw of [details+'<script>alert(1)</script>',details+'<style>p{display:none}</style>',
   '<div hidden>'+details+'</div>','<div onclick="alert(1)">'+details+'</div>',
   details+'<a href="#unsafe">jump</a>',details+'<input type="text">',details+'<form></form>',
   details+'<img src="https://test.invalid/icon.png">','<html><head><meta http-equiv="refresh" content="0;url=https://test.invalid"></head><body>'+details+'</body></html>',
   '<html><head><style>p{display:none}</style></head><body>'+details+'</body></html>',
   '<html><head></head><body hidden>'+details+'</body></html>',
   '<html><head></head><body>'+details+'</body><script>alert(1)</script></html>',
   '<html><body>'+details+'<body onload="alert(1)"></body></html>',
   '<details><p>Missing summary</p></details>',
   '<details><p>Bad first child</p><summary>Late</summary></details>',
   '<details><summary>First</summary><summary>Second</summary></details>',
   '<details><summary><details><summary>Nested interactive</summary></details></summary></details>',
   details+'<summary>Stray</summary>',details.repeat(33),'<div>'.repeat(60)+details+'</div>'.repeat(60),'<p>Ordinary static text</p>',
   'x'.repeat(65537)+details]){
    expect(projectDeclarativeDisclosureSource(raw),raw.slice(0,256)).toBeUndefined();
  }
  const real=projectDeclarativeDisclosureSource(details)!;
  expect(verifiedDeclarativeDisclosure({...real})).toBeUndefined();
 });
});
